#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

use std::process::ExitCode;

#[cfg(not(windows))]
fn main() {
    eprintln!("mas は Windows 11 専用です。");
}

#[cfg(windows)]
mod windows_app {
    use std::{ffi::c_void, path::Path};

    use anyhow::{Context, Result, anyhow};
    use clap::{Parser, Subcommand, ValueEnum};
    use serde::Serialize;
    use windows::{
        Win32::{
            Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
            Foundation::CloseHandle,
            Media::Audio::{
                DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2, IMMDevice,
                IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, eCommunications,
                eConsole, eMultimedia, eRender,
            },
            System::{
                Com::{
                    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                    CoUninitialize, STGM_READ,
                },
                Threading::{
                    OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
                    QueryFullProcessImageNameW,
                },
            },
        },
        core::{GUID, Interface, PCWSTR},
    };
    use windows_core::{HRESULT, IUnknown_Vtbl, imp::define_interface, imp::interface_hierarchy};

    #[derive(Parser)]
    #[command(name = "mas", about = "Windows 11 audio endpoint and session CLI")]
    pub struct Cli {
        #[arg(long, global = true)]
        json: bool,
        #[command(subcommand)]
        command: Command,
    }

    #[derive(Subcommand)]
    enum Command {
        Device {
            #[command(subcommand)]
            command: DeviceCommand,
        },
        Session {
            #[command(subcommand)]
            command: SessionCommand,
        },
    }

    #[derive(Subcommand)]
    enum DeviceCommand {
        List,
        SetDefault {
            #[arg(long)]
            id: String,
            #[arg(
                long = "role",
                value_enum,
                value_delimiter = ',',
                default_value = "console"
            )]
            roles: Vec<Role>,
        },
    }

    #[derive(Subcommand)]
    enum SessionCommand {
        List,
        Mute {
            #[arg(long)]
            process: String,
        },
        Unmute {
            #[arg(long)]
            process: String,
        },
        MuteToggle {
            #[arg(long)]
            process: String,
        },
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
    enum Role {
        Console,
        Multimedia,
        Communications,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Device {
        id: String,
        name: String,
        flow: &'static str,
        default_roles: Vec<&'static str>,
    }
    #[derive(Serialize)]
    struct Devices {
        devices: Vec<Device>,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Session {
        endpoint_id: String,
        endpoint_name: String,
        pid: Option<u32>,
        process: Option<String>,
        muted: Option<bool>,
        error: Option<String>,
    }
    #[derive(Serialize)]
    struct Sessions {
        sessions: Vec<Session>,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct SessionResult {
        pid: Option<u32>,
        endpoint_id: String,
        before: Option<bool>,
        after: Option<bool>,
        error: Option<String>,
    }
    #[derive(Serialize)]
    struct Muted {
        process: String,
        matched: usize,
        changed: usize,
        failed: usize,
        sessions: Vec<SessionResult>,
    }
    #[derive(Serialize)]
    struct ErrorOutput {
        error: ErrorBody,
    }
    #[derive(Serialize)]
    struct ErrorBody {
        code: u8,
        message: String,
    }

    #[repr(u8)]
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub(crate) enum StatusCode {
        Success = 0,
        RuntimeError = 1,
        CliArgumentError = 2,
        DeviceNotFound = 3,
        SessionNotFound = 4,
        PartialSessionFailure = 5,
    }

    impl StatusCode {
        pub(crate) const fn as_u8(self) -> u8 {
            self as u8
        }
    }

    struct ComGuard;
    impl ComGuard {
        fn init() -> Result<Self> {
            unsafe {
                CoInitializeEx(None, COINIT_MULTITHREADED)
                    .ok()
                    .map_err(|e| anyhow!(e))?;
            }
            Ok(Self)
        }
    }
    impl Drop for ComGuard {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }

    define_interface!(
        IPolicyConfig,
        IPolicyConfig_Vtbl,
        0xf8679f50_850a_41cf_9c72_430f290290c8
    );
    interface_hierarchy!(IPolicyConfig, windows_core::IUnknown);
    #[repr(C)]
    pub struct IPolicyConfig_Vtbl {
        base__: IUnknown_Vtbl,
        get_mix_format: usize,
        get_device_format: usize,
        reset_device_format: usize,
        set_device_format: usize,
        get_processing_period: usize,
        set_processing_period: usize,
        get_share_mode: usize,
        set_share_mode: usize,
        get_property_value: usize,
        set_property_value: usize,
        set_default_endpoint: unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT,
        set_endpoint_visibility: usize,
    }
    impl IPolicyConfig {
        unsafe fn set_default_endpoint(&self, id: PCWSTR, role: i32) -> windows_core::Result<()> {
            unsafe {
                (Interface::vtable(self).set_default_endpoint)(Interface::as_raw(self), id, role)
                    .ok()
            }
        }
    }
    const CLSID_POLICY_CONFIG_CLIENT: GUID =
        GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

    pub fn run() -> Result<StatusCode> {
        let requested_json = std::env::args_os().any(|arg| arg == "--json");
        let cli = match Cli::try_parse() {
            Ok(cli) => cli,
            Err(error) => {
                let code = if error.kind() == clap::error::ErrorKind::DisplayHelp
                    || error.kind() == clap::error::ErrorKind::DisplayVersion
                {
                    StatusCode::Success
                } else {
                    StatusCode::CliArgumentError
                };
                if requested_json && code != StatusCode::Success {
                    println!(
                        "{}",
                        serde_json::to_string(&ErrorOutput {
                            error: ErrorBody {
                                code: code.as_u8(),
                                message: error.to_string()
                            }
                        })?
                    );
                } else {
                    error.print()?;
                }
                return Ok(code);
            }
        };
        match execute(cli.json, cli.command) {
            Ok(code) => Ok(code),
            Err((json, code, error)) => {
                if json {
                    println!(
                        "{}",
                        serde_json::to_string(&ErrorOutput {
                            error: ErrorBody {
                                code: code.as_u8(),
                                message: error.to_string()
                            }
                        })?
                    );
                } else {
                    eprintln!("error: {error}");
                }
                Ok(code)
            }
        }
    }

    fn execute(
        json: bool,
        command: Command,
    ) -> std::result::Result<StatusCode, (bool, StatusCode, anyhow::Error)> {
        let _com = ComGuard::init().map_err(|e| (json, StatusCode::RuntimeError, e))?;
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .map_err(|e| (json, StatusCode::RuntimeError, anyhow!(e)))?;
        match command {
            Command::Device {
                command: DeviceCommand::List,
            } => {
                let value =
                    list_devices(&enumerator).map_err(|e| (json, StatusCode::RuntimeError, e))?;
                print_devices(json, &value);
                Ok(StatusCode::Success)
            }
            Command::Device {
                command: DeviceCommand::SetDefault { id, roles },
            } => {
                validate_render_device(&enumerator, &id)
                    .map_err(|e| (json, StatusCode::DeviceNotFound, e))?;
                let role_names = role_names(&roles);
                set_default(&id, &roles).map_err(|e| (json, StatusCode::RuntimeError, e))?;
                if json {
                    print_json(&serde_json::json!({"id": id, "roles": role_names}));
                } else {
                    println!(
                        "既定の再生デバイスを設定しました: {id} ({})",
                        role_names.join(", ")
                    );
                }
                Ok(StatusCode::Success)
            }
            Command::Session {
                command: SessionCommand::List,
            } => {
                let value =
                    list_sessions(&enumerator).map_err(|e| (json, StatusCode::RuntimeError, e))?;
                print_sessions(json, &value);
                Ok(StatusCode::Success)
            }
            Command::Session { command } => {
                let (process, target) = match command {
                    SessionCommand::Mute { process } => (process, Some(true)),
                    SessionCommand::Unmute { process } => (process, Some(false)),
                    SessionCommand::MuteToggle { process } => (process, None),
                    SessionCommand::List => unreachable!(),
                };
                let value = mutate_sessions(&enumerator, &process, target)
                    .map_err(|e| (json, StatusCode::RuntimeError, e))?;
                if value.matched == 0 {
                    return Err((
                        json,
                        StatusCode::SessionNotFound,
                        anyhow!("指定プロセスに一致する Audio Session がありません"),
                    ));
                }
                let code = if value.failed == 0 {
                    StatusCode::Success
                } else {
                    StatusCode::PartialSessionFailure
                };
                print_muted(json, &value);
                Ok(code)
            }
        }
    }

    fn print_json<T: Serialize>(value: &T) {
        println!(
            "{}",
            serde_json::to_string(value).expect("JSON serialization")
        );
    }
    fn print_devices(json: bool, value: &Devices) {
        if json {
            return print_json(value);
        }
        for Device {
            name,
            id,
            default_roles,
            ..
        } in &value.devices
        {
            let default_roles = if default_roles.is_empty() {
                "-".to_owned()
            } else {
                default_roles.join(", ")
            };
            println!("{name}\n  ID: {id}\n  Default roles: {default_roles}",);
        }
    }
    fn print_sessions(json: bool, value: &Sessions) {
        if json {
            return print_json(value);
        }
        for session in &value.sessions {
            println!(
                "{} | PID: {} | process: {} | muted: {}{}",
                session.endpoint_name,
                session.pid.map_or("-".to_owned(), |pid| pid.to_string()),
                session.process.as_deref().unwrap_or("-"),
                session
                    .muted
                    .map_or("-".to_owned(), |muted| muted.to_string()),
                session
                    .error
                    .as_ref()
                    .map_or(String::new(), |error| format!(" | warning: {error}"))
            );
        }
    }
    fn print_muted(json: bool, value: &Muted) {
        if json {
            return print_json(value);
        }
        println!(
            "process: {}; matched: {}; changed: {}; failed: {}",
            value.process, value.matched, value.changed, value.failed
        );
        for session in &value.sessions {
            println!(
                "  PID: {} | {} -> {}{}",
                session.pid.map_or("-".to_owned(), |pid| pid.to_string()),
                session
                    .before
                    .map_or("-".to_owned(), |value| value.to_string()),
                session
                    .after
                    .map_or("-".to_owned(), |value| value.to_string()),
                session
                    .error
                    .as_ref()
                    .map_or(String::new(), |error| format!(" | error: {error}"))
            );
        }
    }
    fn role_name(role: Role) -> &'static str {
        match role {
            Role::Console => "console",
            Role::Multimedia => "multimedia",
            Role::Communications => "communications",
        }
    }
    fn role_names(roles: &[Role]) -> Vec<&'static str> {
        roles.iter().map(|role| role_name(*role)).collect()
    }
    fn role_value(roles: &[Role]) -> Vec<(i32, &'static str)> {
        let mut values = Vec::new();
        for role in roles {
            let value = match role {
                Role::Console => (eConsole.0, "console"),
                Role::Multimedia => (eMultimedia.0, "multimedia"),
                Role::Communications => (eCommunications.0, "communications"),
            };
            if !values.iter().any(|(existing, _)| *existing == value.0) {
                values.push(value);
            }
        }
        values
    }

    fn device_id(device: &IMMDevice) -> Result<String> {
        unsafe { Ok(device.GetId()?.to_string()?) }
    }
    fn device_name(device: &IMMDevice) -> Result<String> {
        unsafe {
            let store = device.OpenPropertyStore(STGM_READ)?;
            let value = store.GetValue(&PKEY_Device_FriendlyName)?;
            let value = &*value.Anonymous.Anonymous;
            if value.vt.0 != 31 {
                return Err(anyhow!("PKEY_Device_FriendlyName is not VT_LPWSTR"));
            }
            Ok(PCWSTR(value.Anonymous.pwszVal.0).to_string()?)
        }
    }
    fn list_devices(enumerator: &IMMDeviceEnumerator) -> Result<Devices> {
        let mut defaults: std::collections::HashMap<String, Vec<&'static str>> =
            std::collections::HashMap::new();
        for (role, name) in [
            (eConsole, "console"),
            (eMultimedia, "multimedia"),
            (eCommunications, "communications"),
        ] {
            if let Ok(device) = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, role) } {
                defaults.entry(device_id(&device)?).or_default().push(name);
            }
        }
        let collection = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }?;
        let mut devices = Vec::new();
        for index in 0..unsafe { collection.GetCount() }? {
            let device = unsafe { collection.Item(index) }?;
            let id = device_id(&device)?;
            let roles = defaults.get(&id).cloned().unwrap_or_default();
            devices.push(Device {
                id,
                name: device_name(&device)?,
                flow: "render",
                default_roles: roles,
            });
        }
        Ok(Devices { devices })
    }
    fn validate_render_device(enumerator: &IMMDeviceEnumerator, id: &str) -> Result<()> {
        let device_id_wide = windows::core::HSTRING::from(id);
        let device = unsafe { enumerator.GetDevice(PCWSTR(device_id_wide.as_ptr())) }
            .context("指定デバイスIDが見つかりません")?;
        if unsafe { device.GetState() }? != DEVICE_STATE_ACTIVE {
            return Err(anyhow!("指定デバイスは有効な再生デバイスではありません"));
        }
        let active = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }?;
        let found = (0..unsafe { active.GetCount() }?).any(|i| {
            unsafe { active.Item(i) }
                .ok()
                .and_then(|device| device_id(&device).ok())
                .as_deref()
                == Some(id)
        });
        if !found {
            return Err(anyhow!("指定デバイスは有効な再生デバイスではありません"));
        }
        Ok(())
    }

    fn set_default(id: &str, roles: &[Role]) -> Result<()> {
        let policy: IPolicyConfig =
            unsafe { CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL) }
                .context("IPolicyConfig を作成できません")?;
        let wide = windows::core::HSTRING::from(id);
        for (value, name) in role_value(roles) {
            unsafe { policy.set_default_endpoint(PCWSTR(wide.as_ptr()), value) }
                .with_context(|| format!("{name} ロールの既定デバイス変更に失敗しました"))?;
        }
        Ok(())
    }

    fn default_endpoint(enumerator: &IMMDeviceEnumerator) -> Result<IMMDevice> {
        unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
            .map_err(|e| anyhow!("既定の再生デバイスを取得できません: {e}"))
    }
    type SessionControl = (IAudioSessionControl2, ISimpleAudioVolume);
    type EndpointSessions = (String, String, Vec<SessionControl>);

    fn session_controls(enumerator: &IMMDeviceEnumerator) -> Result<EndpointSessions> {
        let endpoint = default_endpoint(enumerator)?;
        let id = device_id(&endpoint)?;
        let name = device_name(&endpoint)?;
        let manager: IAudioSessionManager2 = unsafe { endpoint.Activate(CLSCTX_ALL, None) }?;
        let list = unsafe { manager.GetSessionEnumerator() }?;
        let mut controls = Vec::new();
        for index in 0..unsafe { list.GetCount() }? {
            let control = unsafe { list.GetSession(index) }?;
            match (
                control.cast::<IAudioSessionControl2>(),
                control.cast::<ISimpleAudioVolume>(),
            ) {
                (Ok(control2), Ok(volume)) => controls.push((control2, volume)),
                (control2, volume) => eprintln!(
                    "warning: Session {index} を操作可能なインターフェイスへ変換できません: control2={:?}, volume={:?}",
                    control2.err(),
                    volume.err()
                ),
            }
        }
        Ok((id, name, controls))
    }
    fn process_name(pid: u32) -> Option<String> {
        if pid == 0 {
            return None;
        }
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()? };
        let mut buffer = vec![0u16; 32768];
        let mut length = buffer.len() as u32;
        let ok = unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_FORMAT(0),
                windows::core::PWSTR(buffer.as_mut_ptr()),
                &mut length,
            )
        }
        .is_ok();
        unsafe {
            let _ = CloseHandle(handle);
        }
        if !ok {
            return None;
        }
        exe_name_from_path(&String::from_utf16_lossy(&buffer[..length as usize]))
    }

    fn exe_name_from_path(path: &str) -> Option<String> {
        Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
    }
    fn list_sessions(enumerator: &IMMDeviceEnumerator) -> Result<Sessions> {
        let (endpoint_id, endpoint_name, controls) = session_controls(enumerator)?;
        let mut sessions = Vec::new();
        for (control, volume) in controls {
            let pid = unsafe { control.GetProcessId() }.ok();
            let (muted, error) = match unsafe { volume.GetMute() } {
                Ok(muted) => (Some(muted.as_bool()), None),
                Err(error) => {
                    let error = error.to_string();
                    eprintln!("warning: Session のミュート状態を取得できません: {error}");
                    (None, Some(error))
                }
            };
            sessions.push(Session {
                endpoint_id: endpoint_id.clone(),
                endpoint_name: endpoint_name.clone(),
                pid,
                process: pid.and_then(process_name),
                muted,
                error,
            });
        }
        Ok(Sessions { sessions })
    }
    fn mutate_sessions(
        enumerator: &IMMDeviceEnumerator,
        wanted: &str,
        target: Option<bool>,
    ) -> Result<Muted> {
        let (endpoint_id, _, controls) = session_controls(enumerator)?;
        let mut results = Vec::new();
        for (control, volume) in controls {
            let pid = unsafe { control.GetProcessId() }.ok();
            if pid
                .and_then(process_name)
                .is_none_or(|name| !name.eq_ignore_ascii_case(wanted))
            {
                continue;
            }
            let (before, after, error) = match unsafe { volume.GetMute() } {
                Ok(before) => {
                    let before = before.as_bool();
                    let desired = target.unwrap_or(!before);
                    match unsafe { volume.SetMute(desired, std::ptr::null()) } {
                        Ok(()) => (Some(before), Some(desired), None),
                        Err(error) => (Some(before), None, Some(error.to_string())),
                    }
                }
                Err(error) => (None, None, Some(error.to_string())),
            };
            results.push(SessionResult {
                pid,
                endpoint_id: endpoint_id.clone(),
                before,
                after,
                error,
            });
        }
        let changed = results.iter().filter(|x| x.error.is_none()).count();
        let failed = results.len() - changed;
        Ok(Muted {
            process: wanted.to_owned(),
            matched: results.len(),
            changed,
            failed,
            sessions: results,
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn extracts_exe_name_from_windows_path() {
            assert_eq!(
                exe_name_from_path(r"C:\Program Files\Mozilla Firefox\firefox.exe"),
                Some("firefox.exe".to_owned())
            );
        }

        #[test]
        fn compares_exe_names_without_ascii_case() {
            assert!("firefox.exe".eq_ignore_ascii_case("FIREFOX.EXE"));
        }

        #[test]
        fn serializes_session_result() {
            let value = SessionResult {
                pid: Some(42),
                endpoint_id: "endpoint".to_owned(),
                before: Some(false),
                after: Some(true),
                error: None,
            };
            assert!(
                serde_json::to_string(&value)
                    .unwrap()
                    .contains("\"endpointId\":\"endpoint\"")
            );
        }

        #[test]
        fn parses_comma_separated_and_repeated_roles() {
            let cli = Cli::try_parse_from([
                "mas",
                "device",
                "set-default",
                "--id",
                "endpoint",
                "--role",
                "console,multimedia",
                "--role",
                "communications",
            ])
            .unwrap();
            let Command::Device {
                command: DeviceCommand::SetDefault { roles, .. },
            } = cli.command
            else {
                panic!("expected device set-default command");
            };
            assert_eq!(
                roles,
                vec![Role::Console, Role::Multimedia, Role::Communications]
            );
        }
    }
}

#[cfg(windows)]
fn main() -> ExitCode {
    match windows_app::run() {
        Ok(code) => ExitCode::from(code.as_u8()),
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}
