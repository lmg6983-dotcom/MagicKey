// Windows 시작할 때 켜기 — HKCU 의 ...\CurrentVersion\Run 에 "MagicKey" 값을 직접 쓴다.
//   전에 쓰던 tauri-plugin-autostart 에는 두 가지 문제가 있었다.
//   첫째, exe 경로를 따옴표 없이 써서 사용자 폴더 이름에 빈칸이 있으면 Windows 가 켜지 못했다.
//   둘째, 새 설치 파일을 손으로 깔면서 "먼저 지우기"를 고르면 지우개(Tauri NSIS)가 이 값을 지웠다.
//   그래서 재부팅해 보면 체크가 풀려 있었다.
//   이제는 켠 것을 autostart.txt 에도 적어 두고, 매직키가 켜질 때마다 값이 없거나 다른 exe 를 가리키면 다시 쓴다.
//   작업 관리자 › 시작 앱에서 끈 것(StartupApproved)은 존중한다: 체크만 풀려 보이고, 다시 체크하면 그때 켠다.
use std::path::Path;

#[cfg(windows)]
mod reg {
    use windows_registry::{Type, CURRENT_USER};
    const NAME: &str = "MagicKey";
    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    /// 작업 관리자가 "사용"으로 적는 값 (02 + 0 열한 개)
    const ENABLED: [u8; 12] = [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

    pub fn get() -> Option<String> {
        CURRENT_USER.open(RUN).and_then(|k| k.get_string(NAME)).ok()
    }

    /// 작업 관리자 › 시작 앱에서 끄지 않았나 — 끄면 끈 때(시각)가 뒤 8바이트에 적힌다
    pub fn approved() -> bool {
        match CURRENT_USER.open(APPROVED).and_then(|k| k.get_value(NAME)) {
            Ok(v) => v.len() < 8 || v[v.len() - 8..].iter().all(|b| *b == 0),
            Err(_) => true, // 값이 없으면 Windows 는 켠 것으로 본다
        }
    }

    pub fn set(cmd: &str) -> windows_registry::Result<()> {
        CURRENT_USER.create(RUN)?.set_string(NAME, cmd)
    }

    pub fn approve() -> windows_registry::Result<()> {
        CURRENT_USER.create(APPROVED)?.set_bytes(NAME, Type::Bytes, &ENABLED)
    }

    pub fn remove() -> windows_registry::Result<()> {
        match CURRENT_USER.options().write().open(RUN).and_then(|k| k.remove_value(NAME)) {
            Err(e) if e.code().0 == 0x8007_0002_u32 as i32 => Ok(()), // 이미 없음 (ERROR_FILE_NOT_FOUND)
            r => r,
        }
    }
}

#[cfg(windows)]
/// Run 에 적을 명령 — 빈칸이 있는 경로도 되게 따옴표로 (메모킹 installer-hooks.nsh 와 같게)
fn command() -> Option<String> {
    std::env::current_exe().ok().map(|p| format!("\"{}\"", p.display()))
}

/// 트레이 체크 — Run 에 있고 작업 관리자에서 끄지 않았을 때
pub fn is_on() -> bool {
    #[cfg(windows)]
    return reg::get().is_some() && reg::approved();
    #[cfg(not(windows))]
    false
}

/// 체크를 바꿀 때
pub fn set(file: &Path, on: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        if on {
            let cmd = command().ok_or("매직키 exe 자리를 모르겠어요")?;
            reg::set(&cmd).and_then(|_| reg::approve()).map_err(|e| e.to_string())?;
            if let Some(dir) = file.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            std::fs::write(file, "on").map_err(|e| e.to_string())
        } else {
            let _ = std::fs::remove_file(file);
            reg::remove().map_err(|e| e.to_string())
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (file, on);
        Err("Windows 에서만 돼요".into())
    }
}

/// 켤 때마다: 켜 두었는데(파일, 또는 예전 판이 적은 값) Run 값이 없거나 다른 exe 를 가리키면 다시 쓴다
pub fn keep(file: &Path) {
    #[cfg(windows)]
    {
        if cfg!(debug_assertions) {
            return; // 개발 판이 설치한 판의 자동 실행을 제 exe 로 바꾸지 않게
        }
        let now = reg::get();
        if !file.exists() && now.is_none() {
            return;
        }
        let Some(cmd) = command() else { return };
        if now.as_deref() != Some(cmd.as_str()) && reg::set(&cmd).is_err() {
            return;
        }
        if !file.exists() {
            let _ = std::fs::write(file, "on"); // 예전 판(플러그인)에서 켰던 것을 이어받기
        }
    }
    #[cfg(not(windows))]
    let _ = file;
}
