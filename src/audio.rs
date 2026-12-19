use std::collections::HashMap;
use std::ffi::c_void;
use std::path::Path;
use std::sync::Arc;
use windows::core::{
    implement, IInspectable, IUnknown, Interface, Ref, Result, BOOL, GUID, HRESULT, HSTRING,
    PCWSTR, PWSTR,
};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, E_NOINTERFACE, S_OK};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::System::WinRT::RoGetActivationFactory;

const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const IID_POLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
const IID_APP_POLICY: [GUID; 2] = [
    GUID::from_u128(0xab3d4648_e242_459f_b02f_541c70306324),
    GUID::from_u128(0x2a59116d_6c4f_45e0_a74f_707e3fef9258),
];

const OUR_CHANGE: GUID = GUID::from_u128(0x6d3a3c1e_4f0b_4c8e_9a51_63b2f0a7e3c1);

pub const SYSTEM: &str = "system";

pub type Wake = Arc<dyn Fn(bool) + Send + Sync>;

#[implement(IAudioSessionNotification)]
struct Watcher {
    wake: Wake,
}

impl IAudioSessionNotification_Impl for Watcher_Impl {
    fn OnSessionCreated(&self, _session: Ref<'_, IAudioSessionControl>) -> Result<()> {
        (self.wake)(true);
        Ok(())
    }
}

#[implement(IAudioSessionEvents)]
struct Listener {
    wake: Wake,
}

impl IAudioSessionEvents_Impl for Listener_Impl {
    fn OnDisplayNameChanged(&self, _name: &PCWSTR, _context: *const GUID) -> Result<()> {
        Ok(())
    }

    fn OnIconPathChanged(&self, _path: &PCWSTR, _context: *const GUID) -> Result<()> {
        Ok(())
    }

    fn OnSimpleVolumeChanged(&self, _volume: f32, _mute: BOOL, context: *const GUID) -> Result<()> {
        if context.is_null() || unsafe { *context } != OUR_CHANGE {
            (self.wake)(false);
        }
        Ok(())
    }

    fn OnChannelVolumeChanged(
        &self,
        _count: u32,
        _volumes: *const f32,
        _changed: u32,
        _context: *const GUID,
    ) -> Result<()> {
        Ok(())
    }

    fn OnGroupingParamChanged(&self, _param: *const GUID, _context: *const GUID) -> Result<()> {
        Ok(())
    }

    fn OnStateChanged(&self, _state: AudioSessionState) -> Result<()> {
        (self.wake)(true);
        Ok(())
    }

    fn OnSessionDisconnected(&self, _reason: AudioSessionDisconnectReason) -> Result<()> {
        (self.wake)(true);
        Ok(())
    }
}

struct Watched {
    id: String,
    manager: IAudioSessionManager2,
    watcher: IAudioSessionNotification,
}

pub struct Output {
    pub id: String,
    pub name: String,
}

pub struct Session {
    pub exe: String,
    pub active: bool,
    key: String,
    control: IAudioSessionControl,
    volume: ISimpleAudioVolume,
    listener: Option<IAudioSessionEvents>,
}

impl Session {
    fn release(&mut self) {
        if let Some(l) = self.listener.take() {
            unsafe {
                let _ = self.control.UnregisterAudioSessionNotification(&l);
            }
        }
    }
}

pub struct Audio {
    devices: IMMDeviceEnumerator,
    wake: Wake,
    watched: Vec<Watched>,
    sessions: Vec<Session>,
    names: HashMap<u32, String>,
}

impl Drop for Audio {
    fn drop(&mut self) {
        for s in &mut self.sessions {
            s.release();
        }
        for w in &self.watched {
            unsafe {
                let _ = w.manager.UnregisterSessionNotification(&w.watcher);
            }
        }
    }
}

unsafe fn take(p: PWSTR) -> String {
    let s = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0 as *const c_void));
    s
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn method(object: *mut c_void, index: usize) -> *const c_void {
    let vtable = *(object as *const *const *const c_void);
    *vtable.add(index)
}

fn exe_of(pid: u32) -> String {
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok {
            return String::new();
        }
        let path = String::from_utf16_lossy(&buf[..size as usize]);
        Path::new(&path)
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    }
}

impl Audio {
    pub fn new(wake: Wake) -> Result<Self> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            Ok(Self {
                devices: CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?,
                wake,
                watched: Vec::new(),
                sessions: Vec::new(),
                names: HashMap::new(),
            })
        }
    }

    fn watch(&mut self, devices: &[IMMDevice]) {
        let mut keep = Vec::new();
        for device in devices {
            let Some(id) = (unsafe { device.GetId().ok().map(|p| take(p)) }) else {
                continue;
            };
            if let Some(pos) = self.watched.iter().position(|w| w.id == id) {
                keep.push(self.watched.swap_remove(pos));
                continue;
            }
            unsafe {
                let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                    continue;
                };
                let _ = manager.GetSessionEnumerator();
                let watcher: IAudioSessionNotification = Watcher {
                    wake: self.wake.clone(),
                }
                .into();
                if manager.RegisterSessionNotification(&watcher).is_ok() {
                    keep.push(Watched {
                        id,
                        manager,
                        watcher,
                    });
                }
            }
        }
        for gone in self.watched.drain(..) {
            unsafe {
                let _ = gone.manager.UnregisterSessionNotification(&gone.watcher);
            }
        }
        self.watched = keep;
    }

    fn active_devices(&self) -> Vec<IMMDevice> {
        unsafe {
            let Ok(list) = self
                .devices
                .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            else {
                return Vec::new();
            };
            (0..list.GetCount().unwrap_or(0))
                .filter_map(|i| list.Item(i).ok())
                .collect()
        }
    }

    pub fn outputs(&self) -> Vec<Output> {
        self.active_devices()
            .into_iter()
            .filter_map(|d| unsafe {
                let id = take(d.GetId().ok()?);
                let name = d
                    .OpenPropertyStore(STGM_READ)
                    .and_then(|p| p.GetValue(&PKEY_Device_FriendlyName))
                    .map(|v| v.to_string())
                    .unwrap_or_default();
                Some(Output { id, name })
            })
            .collect()
    }

    fn microphone(&self) -> Option<IAudioEndpointVolume> {
        unsafe {
            let d = self
                .devices
                .GetDefaultAudioEndpoint(eCapture, eConsole)
                .ok()?;
            d.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok()
        }
    }

    pub fn mic_muted(&self) -> Option<bool> {
        unsafe { self.microphone()?.GetMute().ok().map(|m| m.as_bool()) }
    }

    pub fn toggle_mic(&self) -> Option<bool> {
        let mic = self.microphone()?;
        unsafe {
            let muted = !mic.GetMute().ok()?.as_bool();
            mic.SetMute(muted, std::ptr::null()).ok()?;
            Some(muted)
        }
    }

    pub fn default_output(&self) -> Option<String> {
        unsafe {
            let d = self
                .devices
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .ok()?;
            Some(take(d.GetId().ok()?))
        }
    }

    pub fn set_default_output(&self, id: &str) -> Result<()> {
        unsafe {
            let unknown: IUnknown = CoCreateInstance(&CLSID_POLICY_CONFIG, None, CLSCTX_ALL)?;
            let mut raw = std::ptr::null_mut();
            unknown.query(&IID_POLICY_CONFIG, &mut raw).ok()?;
            let policy = IUnknown::from_raw(raw);
            let set: unsafe extern "system" fn(*mut c_void, PCWSTR, ERole) -> HRESULT =
                std::mem::transmute(method(policy.as_raw(), 13));
            let id = wide(id);
            for role in [eConsole, eMultimedia, eCommunications] {
                set(policy.as_raw(), PCWSTR(id.as_ptr()), role).ok()?;
            }
            Ok(())
        }
    }

    pub fn reset_app_routing(&self) -> Result<()> {
        unsafe {
            let factory: IInspectable =
                RoGetActivationFactory(&HSTRING::from("Windows.Media.Internal.AudioPolicyConfig"))?;
            let mut last = Err(windows::core::Error::from_hresult(E_NOINTERFACE));
            for iid in IID_APP_POLICY {
                let mut raw = std::ptr::null_mut();
                if factory.query(&iid, &mut raw).is_ok() && !raw.is_null() {
                    let policy = IUnknown::from_raw(raw);
                    let clear: unsafe extern "system" fn(*mut c_void) -> HRESULT =
                        std::mem::transmute(method(policy.as_raw(), 27));
                    last = clear(policy.as_raw()).ok();
                    if last.is_ok() {
                        break;
                    }
                }
            }
            last
        }
    }

    pub fn refresh_sessions(&mut self) {
        let devices = self.active_devices();
        self.watch(&devices);
        let mut old = std::mem::take(&mut self.sessions);
        let mut sessions = Vec::new();
        for w in &self.watched {
            unsafe {
                let Ok(list) = w.manager.GetSessionEnumerator() else {
                    continue;
                };
                for i in 0..list.GetCount().unwrap_or(0) {
                    let Ok(control) = list.GetSession(i) else {
                        continue;
                    };
                    let state = control.GetState().unwrap_or(AudioSessionStateExpired);
                    if state == AudioSessionStateExpired {
                        continue;
                    }
                    let Ok(details) = control.cast::<IAudioSessionControl2>() else {
                        continue;
                    };
                    let key = format!(
                        "{}|{}",
                        w.id,
                        details
                            .GetSessionInstanceIdentifier()
                            .map(|p| take(p))
                            .unwrap_or_default()
                    );
                    if let Some(pos) = old.iter().position(|s| s.key == key) {
                        let mut kept = old.swap_remove(pos);
                        kept.active = state == AudioSessionStateActive;
                        sessions.push(kept);
                        continue;
                    }
                    let Ok(volume) = control.cast::<ISimpleAudioVolume>() else {
                        continue;
                    };
                    let exe = if details.IsSystemSoundsSession() == S_OK {
                        SYSTEM.to_string()
                    } else {
                        let pid = details.GetProcessId().unwrap_or(0);
                        if pid == 0 {
                            continue;
                        }
                        self.names.entry(pid).or_insert_with(|| exe_of(pid)).clone()
                    };
                    if exe.is_empty() {
                        continue;
                    }
                    let listener: IAudioSessionEvents = Listener {
                        wake: self.wake.clone(),
                    }
                    .into();
                    let listener = control
                        .RegisterAudioSessionNotification(&listener)
                        .ok()
                        .map(|_| listener);
                    sessions.push(Session {
                        exe,
                        active: state == AudioSessionStateActive,
                        key,
                        control,
                        volume,
                        listener,
                    });
                }
            }
        }
        for mut gone in old {
            gone.release();
        }
        if self.names.len() > 512 {
            self.names.clear();
        }
        self.sessions = sessions;
    }

    pub fn sessions(&self) -> &[Session] {
        &self.sessions
    }

    pub fn apply(&self, target: impl Fn(&str) -> (u8, bool)) {
        for s in &self.sessions {
            let (level, muted) = target(&s.exe);
            let level = level as f32 / 100.0;
            unsafe {
                if s.volume
                    .GetMasterVolume()
                    .map_or(true, |v| (v - level).abs() > 0.004)
                {
                    let _ = s.volume.SetMasterVolume(level, &OUR_CHANGE);
                }
                if s.volume.GetMute().map_or(true, |m| m.as_bool() != muted) {
                    let _ = s.volume.SetMute(muted, &OUR_CHANGE);
                }
            }
        }
    }
}
