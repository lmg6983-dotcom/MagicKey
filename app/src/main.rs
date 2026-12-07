// MagicKey — Ctrl+Alt+Space (바꿀 수 있음) 로 어디서든 여는 만능 입력창 (메모킹 메모 · 앱 · 파일 · 폴더 찾기, 계산 · 날짜 계산, 웹 검색, 웹 AI)
//   창은 늘 떠 있다가 보였다 숨었다 한다 (다른 곳을 누르면 숨음). 끝내기는 알림 영역 아이콘에서.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use magickey_core::index::{self, Entry, Found};
use magickey_core::memo::{self, Memo, MemoHit, Shelf};
use magickey_core::{calc, date, web, Answer};
use magicsystem_core::{client as opms_client, search as opms_search, settings as opms_settings};
use serde::Serialize;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::Wry;
use tauri_plugin_updater::{Update, UpdaterExt};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use tauri_plugin_opener::OpenerExt;

mod autostart;
mod drag;
mod front;
mod schedule;
mod shellicon;
mod keyhook;
mod webview;

const STALE: Duration = Duration::from_secs(10 * 60); // 매직키를 열 때 이보다 오래된 목록이면 뒤에서 새로 만든다
// 새 파일 · 지운 파일이 늦게 보이지 않게 (메모킹 Electron 매직키와 같은 간격):
//   매직키를 열 때마다 자주 바뀌는 폴더만 얕게 다시 훑고(4초에 한 번까지), 파일 · 폴더가 하나도 안 찾아지면 전체도 다시 훑는다(2분에 한 번까지)
const QUICK_GAP: Duration = Duration::from_secs(4);
const MISS_GAP: Duration = Duration::from_secs(120);

struct Index {
    entries: RwLock<Arc<Vec<Entry>>>,
    built: Mutex<Option<SystemTime>>,
    building: AtomicBool,
    cache: PathBuf,
    /// 방금 보여 준 경로 — 창이 보낸 경로 중 이것만 열고 복사한다 (아무 경로나 열지 않게)
    shown: Mutex<HashSet<String>>,
    /// 자주 바뀌는 폴더 (바탕 화면 · 다운로드 · 문서 · 메모 폴더) — 얕게 자주 다시 훑는다
    hot: Vec<PathBuf>,
    quick_at: Mutex<Option<Instant>>,
    miss_at: Mutex<Option<Instant>>,
    /// 목록이 바뀌면 매직키 창에 알린다 (magic:index — 쓴 글로 다시 찾는다)
    app: AppHandle,
}

impl Index {
    fn new(cache: PathBuf, hot: Vec<PathBuf>, app: AppHandle) -> Arc<Self> {
        let built = std::fs::metadata(&cache).and_then(|m| m.modified()).ok();
        let me = Arc::new(Index {
            entries: RwLock::default(),
            built: Mutex::new(built),
            building: AtomicBool::new(false),
            cache,
            shown: Mutex::default(),
            hot,
            quick_at: Mutex::default(),
            miss_at: Mutex::default(),
            app,
        });
        let bg = me.clone();
        std::thread::spawn(move || {
            if let Some(list) = index::load(&bg.cache) {
                *bg.entries.write().unwrap() = Arc::new(list);
            }
            bg.touch();
        });
        me
    }

    /// 목록이 없거나 오래됐으면 뒤에서 새로 만든다 (만드는 동안에도 지난 목록으로 찾는다)
    fn touch(self: &Arc<Self>) {
        let fresh = self.built.lock().unwrap().is_some_and(|t| t.elapsed().unwrap_or(STALE) < STALE);
        if (fresh && !self.entries.read().unwrap().is_empty()) || self.building.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.clone();
        std::thread::spawn(move || {
            let list = index::crawl(&index::default_roots(), index::MAX_ENTRIES);
            let _ = index::save(&list, &me.cache); // 저장 못 해도 지금은 쓸 수 있다
            *me.entries.write().unwrap() = Arc::new(list);
            *me.built.lock().unwrap() = Some(SystemTime::now());
            me.building.store(false, Ordering::SeqCst);
            let _ = me.app.emit_to("main", "magic:index", ());
        });
    }

    /// 자주 바뀌는 폴더만 얕게 다시 훑어 새 파일은 넣고 지운 파일은 뺀다 (4초에 한 번까지)
    fn quick(self: &Arc<Self>) {
        let mut at = self.quick_at.lock().unwrap();
        if at.is_some_and(|t| t.elapsed() < QUICK_GAP) {
            return;
        }
        *at = Some(Instant::now());
        let me = self.clone();
        std::thread::spawn(move || {
            let now = me.entries.read().unwrap().clone();
            if let Some(list) = index::refresh_shallow(&now, &me.hot, 2) {
                *me.entries.write().unwrap() = Arc::new(list);
                let _ = me.app.emit_to("main", "magic:index", ());
            }
        });
    }

    /// 파일 · 폴더가 하나도 안 찾아질 때: 얕게 다시 훑고, 전체도 다시 (2분에 한 번까지)
    fn missed(self: &Arc<Self>) {
        self.quick();
        let mut at = self.miss_at.lock().unwrap();
        if at.is_some_and(|t| t.elapsed() < MISS_GAP) {
            return;
        }
        *at = Some(Instant::now());
        *self.built.lock().unwrap() = None;
        self.touch();
    }
}

/// 자주 바뀌는 폴더 — 사용자 폴더의 바탕 화면 · 다운로드 · 문서(전자포대 포함), 메모킹 메모 폴더
fn hot_dirs(memo_root: Option<&PathBuf>) -> Vec<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let mut dirs: Vec<PathBuf> = home.iter().flat_map(|h| ["Desktop", "Downloads", "Documents", r"OneDrive\Desktop", r"OneDrive\Documents"].map(|d| h.join(d))).collect();
    dirs.extend(memo_root.cloned());
    dirs.retain(|d| d.is_dir());
    dirs
}

/// 메모킹 메모 — 메모킹이 이 PC 에 있을 때만 (메모 폴더는 읽기만, 열기는 메모킹에게)
struct Memos {
    root: Option<PathBuf>,
    settings: Option<PathBuf>,
    /// 메모킹이 새 메모 만들기(`--new-memo-file=`)를 아는가 — 메모킹이 업데이트될 수 있어 열 때마다 다시 본다
    can_make: AtomicBool,
    /// 메모킹이 "일정 추가"(--new-schedule-file)를 알아듣는가 — 옛 메모킹은 알림 맞춰 저장(메모 + 알림)으로 대신
    can_schedule: AtomicBool,
    /// 메모킹 실행 파일 (없으면 메모 파일을 기본 앱으로 연다)
    exe: Option<PathBuf>,
    shelf: Mutex<Shelf>,
    list: RwLock<Arc<Vec<Memo>>>,
    busy: AtomicBool,
    /// 방금 보여 준 메모 id — 이것만 연다
    shown: Mutex<HashSet<String>>,
}

impl Memos {
    /// 메모킹 설정(%APPDATA%\MemoKing\settings.json)의 메모 폴더, 없으면 메모킹 기본값(문서\메모킹)
    fn find(app: &AppHandle) -> Arc<Self> {
        let p = app.path();
        let memoking = p.config_dir().ok().map(|d| d.join("MemoKing")).filter(|d| d.is_dir());
        // 메모킹에게 MagicKey 가 여기 있다고 알린다 → 메모킹(0.77~)은 매직키 단축키를 넘긴다 (메모킹이 없으면 폴더를 만들지 않는다)
        if let (Some(dir), Ok(exe)) = (&memoking, std::env::current_exe()) {
            let note = serde_json::json!({ "exe": exe, "pid": std::process::id(), "version": env!("CARGO_PKG_VERSION") }); // pid: 켜져 있을 때만 넘기게
            let _ = std::fs::write(dir.join("magickey.json"), note.to_string());
        }
        let file = memoking.map(|d| d.join("settings.json"));
        let settings = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok());
        let root = settings
            .as_deref()
            .and_then(memo::vault_from_settings)
            .or_else(|| p.document_dir().ok().map(|d| d.join("메모킹")))
            .filter(|r| r.is_dir());
        // 메모킹 1.0~ (Rust · Tauri 사용자별 설치: %LOCALAPPDATA%\MemoKing), 없으면 예전 Electron 판 (%LOCALAPPDATA%\Programs\MemoKing)
        //   예전에는 Electron 자리만 봐서, 1.0 으로 넘어오며 그 폴더가 지워지자 새 메모 · 일정 추가 · 메모 열기가 모두 숨었다
        let exe = p.local_data_dir().ok().and_then(|d| [d.join("MemoKing"), d.join("Programs").join("MemoKing")].into_iter().map(|dir| dir.join("MemoKing.exe")).find(|e| e.is_file()));
        let me = Arc::new(Memos { root, settings: file, can_make: AtomicBool::new(false), can_schedule: AtomicBool::new(false), exe, shelf: Mutex::default(), list: RwLock::default(), busy: AtomicBool::new(false), shown: Mutex::default() });
        me.touch();
        me
    }

    /// 메모킹 설정 글 (없으면 빈 글)
    fn settings_json(&self) -> String {
        self.settings.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default()
    }

    /// 뒤에서 메모 폴더를 다시 훑는다 (바뀐 파일만 새로 읽음, 그동안은 지난 목록으로 찾는다)
    fn touch(self: &Arc<Self>) {
        let Some(root) = self.root.clone() else { return };
        let json = self.settings_json();
        self.can_make.store(self.exe.is_some() && memo::knows_magickey(&json), Ordering::SeqCst);
        self.can_schedule.store(self.exe.is_some() && memo::knows_schedule(&json), Ordering::SeqCst);
        if self.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.clone();
        std::thread::spawn(move || {
            let list = me.shelf.lock().unwrap().refresh(&root);
            *me.list.write().unwrap() = Arc::new(list);
            me.busy.store(false, Ordering::SeqCst);
        });
    }
}

/// MagicSystem (따로 설치하는 OPMS 찾기 앱, 예전 이름 MagicSystem) — 켜질 때 설정 폴더의 magicsystem.json 에 실행 파일 위치를 적는다
struct MagicSystem {
    /// %APPDATA% (설정 폴더들이 있는 곳)
    config: Option<PathBuf>,
    /// 메모킹 설정 (MagicSystem 설정에 없는 서버 주소 · 번호 양식은 여기서)
    memoking: Option<PathBuf>,
}

impl MagicSystem {
    /// 설치된 MagicSystem: (설정 폴더, 실행 파일) — 새 이름이 먼저, 없으면 예전 MagicSystem
    ///   (설치 · 삭제가 MagicKey 가 켜져 있는 사이에도 바뀌어 매번 본다)
    fn found(&self) -> Option<(PathBuf, PathBuf)> {
        let config = self.config.as_ref()?;
        [(opms_settings::APP_DIR, "magicsystem.json"), (opms_settings::LEGACY_APP_DIR, "magicopms.json")].into_iter().find_map(|(dir, note)| {
            let dir = config.join(dir);
            let exe = PathBuf::from(opms_settings::read(&dir.join(note)).get("exe")?.as_str()?);
            exe.is_file().then_some((dir, exe))
        })
    }

    fn exe(&self) -> Option<PathBuf> {
        self.found().map(|(_, exe)| exe)
    }

    /// MagicSystem 이 쓰는 서버 주소 · 배운 번호 양식 (MagicSystem 설정 > 메모킹 설정 — 같은 코어로)
    fn settings(&self) -> opms_settings::Settings {
        let own = self.found().map(|(d, _)| opms_settings::read(&d.join("settings.json"))).unwrap_or_default();
        let mk = self.memoking.as_ref().map(|f| opms_settings::read(f)).unwrap_or_default();
        opms_settings::effective(&own, &mk)
    }
}

/// OPMS 저절로 찾기 — 사건번호를 온전히 썼거나 한 번 찾아 본 번호와 같은 꼴이면, 고르기 전에 사건을 보여 준다
///   (메모킹 매직키와 같게: 정확한 것부터 6건, 나머지는 "OPMS 다른 n건 더 보기"). 짧게 기다리고 다시 하지 않는다
#[derive(Serialize)]
struct OpmsCase {
    idx: String,
    ourref: String,
    yourref: String,
    n_app: String,
    applicant: String,
    title: String,
    accepted: String,
}

#[tauri::command]
async fn opms_auto(text: String, mo: State<'_, MagicSystem>) -> Result<serde_json::Value, String> {
    let s = mo.settings();
    let q: String = text.trim().chars().take(40).collect();
    if s.host.is_empty() || mo.exe().is_none() || !opms_search::auto_query(&q, &s.shapes) {
        return Ok(serde_json::json!({ "cases": [], "total": 0 }));
    }
    let found = tauri::async_runtime::spawn_blocking(move || opms_client::quick_search(&s.host, &q, 60, Duration::from_secs(5))).await.map_err(|e| e.to_string())?;
    let (rows, total) = found.map_err(|e| if e.offline { "사내망에 연결돼 있지 않아 OPMS 를 찾지 못했어요".to_string() } else { e.message })?;
    let g = |r: &magicsystem_core::Row, k: &str| magicsystem_core::get(r, k).to_string();
    let cases: Vec<OpmsCase> = rows
        .iter()
        .filter(|(_, score)| *score > 0)
        .take(6)
        .map(|(r, _)| OpmsCase {
            idx: g(r, "idx"),
            ourref: g(r, "ourref"),
            yourref: g(r, "yourref"),
            n_app: g(r, "n_app"),
            applicant: g(r, "applicant"),
            title: g(r, "title_kor"),
            accepted: magicsystem_core::resultset::clean_date(&g(r, "d_accept")),
        })
        .collect();
    Ok(serde_json::json!({ "cases": cases, "total": total }))
}

/// OPMS 에서 찾기 — MagicSystem 을 `--search=<글>` 로 (켜져 있으면 그 창에서 찾는다)
#[tauri::command]
fn open_opms(text: String, mo: State<MagicSystem>) -> Result<(), String> {
    let exe = mo.exe().ok_or("MagicSystem 이 설치돼 있지 않아요")?;
    let q: String = text.lines().next().unwrap_or("").trim().chars().take(60).collect();
    if opms_search::query_kind(&q).is_none() {
        return Err("OPMS 에서 찾을 글이 아니에요".into());
    }
    std::process::Command::new(exe).arg(format!("--search={q}")).spawn().map(|_| ()).map_err(|e| format!("MagicSystem 을 열지 못했어요: {e}"))
}

#[derive(Serialize)]
struct Calc {
    kind: &'static str,
    #[serde(flatten)]
    answer: Answer,
}

#[derive(Serialize)]
struct QueryOut {
    calc: Option<Calc>,
    site: Option<String>,
    question: bool,
    memos: Vec<MemoHit>,
    /// '새 메모' 줄을 보여 줄까 (메모킹이 알아듣고, 기능을 켜 둠)
    #[serde(rename = "newMemo")]
    new_memo: bool,
    /// '일정 추가' 줄 (일정 캡슐) — 첫 줄을 메모킹 일정 탭과 같은 규칙으로 읽은 날짜 · 이름 (날짜 계산 글이 아님, schedule.rs)
    schedule: Option<schedule::Preview>,
    /// 'OPMS 에서 찾기' 줄 (MagicSystem 이 있고, 사건번호 · 이름 · 초성 같은 글)
    opms: bool,
    /// 고르기 전에 저절로 찾을 글 (온전한 사건번호 · 찾아 본 번호와 같은 꼴, 서버 주소가 있음) → 창이 opms_auto 를 부른다
    #[serde(rename = "opmsAuto")]
    opms_auto: bool,
    #[serde(rename = "memoMore")]
    memo_more: usize,
    #[serde(flatten)]
    found: Found,
    indexed: usize,
    building: bool,
}

/// 칠 때마다: 계산 · 날짜 계산, 사이트 주소, 묻는 글인가, 앱 · 폴더 · 파일 (mods = 켜 둔 기능)
///   async: 메인 스레드 밖에서 돈다 (이름 수십만 개를 훑는 동안 창이 굳지 않게)
#[tauri::command]
async fn query(text: String, mods: Vec<String>, idx: State<'_, Arc<Index>>, notes: State<'_, Arc<Memos>>, mo: State<'_, MagicSystem>) -> Result<QueryOut, String> {
    let on = |m: &str| mods.iter().any(|x| x == m);
    let text: String = text.chars().take(200).collect();
    let calc = on("calc").then(|| {
        date::date_calc(&text, chrono::Local::now().naive_local())
            .map(|answer| Calc { kind: "date", answer })
            .or_else(|| calc::calc(&text).map(|answer| Calc { kind: "calc", answer }))
    });
    let show_opms = on("opms") && opms_search::query_kind(&text).is_some() && mo.exe().is_some();
    let date_calc = calc.as_ref().is_some_and(|c| c.as_ref().is_some_and(|c| c.kind == "date"));
    let new_memo = on("memo") && notes.can_make.load(Ordering::SeqCst);
    let (memos, memo_more) = memo::search(&notes.list.read().unwrap().clone(), &text, if on("notes") { 4 } else { 0 });
    notes.shown.lock().unwrap().extend(memos.iter().map(|m| m.id.clone()));
    let entries = idx.entries.read().unwrap().clone();
    let limits = (if on("apps") { 4 } else { 0 }, if on("files") { 3 } else { 0 }, if on("files") { 6 } else { 0 });
    let mut found = index::search(&entries, &text, limits);
    // 목록을 다시 훑기 전에 지운 것은 바로 뺀다 (보이는 몇 줄만 확인)
    for list in [&mut found.apps, &mut found.folders, &mut found.files] {
        list.retain(|h| std::path::Path::new(&h.path).exists());
    }
    if on("files") && found.folders.is_empty() && found.files.is_empty() && text.trim().chars().count() >= 2 {
        idx.missed(); // 새로 생긴 것일 수 있다 — 다시 훑고 나면 magic:index 로 다시 찾는다
    }
    // 더하기만 한다 (답이 순서가 바뀌어 와도 창에 보이는 줄은 늘 열 수 있게) — 창을 띄울 때 비운다
    idx.shown.lock().unwrap().extend(found.apps.iter().chain(&found.folders).chain(&found.files).map(|h| h.path.clone()));
    Ok(QueryOut {
        calc: calc.flatten(),
        site: on("web").then(|| web::site_url(&text)).flatten(),
        question: web::looks_like_question(&text),
        memos,
        new_memo,
        // 일정 캡슐을 켜 뒀고 메모킹이 알아들으면 (새 메모 캡슐과 따로 — 새 메모를 꺼도 일정은 된다)
        schedule: (on("schedule") && notes.can_make.load(Ordering::SeqCst) && !date_calc).then(|| schedule::preview(&text, chrono::Local::now())).flatten(),
        opms: show_opms,
        opms_auto: show_opms && { let s = mo.settings(); !s.host.is_empty() && opms_search::auto_query(text.trim(), &s.shapes) },
        memo_more,
        found,
        indexed: entries.len(),
        building: idx.building.load(Ordering::SeqCst),
    })
}

// ---------- 모두 찾기 ----------
//   매직키 창에서 "다른 n건 더 보기" 를 고르면 뜬다 (메모킹 Electron 매직키의 모두 찾기 창과 같은 것).
//   찾은 것을 모두 한 줄씩 · 종류 탭 · 이름 · 경로 · 크기 · 고친 때로 줄 세우기 (finder.js)

/// 모두 찾기 창에 넘길 글과 켜 둔 기능
#[derive(Default, Clone, Serialize)]
struct AllQuery {
    text: String,
    mods: Vec<String>,
}

#[derive(Default)]
struct Finder(Mutex<AllQuery>);

// 창을 만드는 명령은 async 여야 한다: 동기 명령 안에서 만들면 Windows WebView2 가 멈춰
//   흰 창만 뜨고 닫히지도 않는다 (tauri-apps/wry#583)
#[tauri::command]
async fn open_all(app: AppHandle, text: String, mods: Vec<String>, f: State<'_, Finder>) -> Result<(), String> {
    let q = AllQuery { text, mods };
    *f.0.lock().unwrap() = q.clone();
    if let Some(w) = app.get_webview_window("finder") {
        let _ = w.emit("finder:query", q);
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    webview::window(&app, "finder", "finder.html")
        .title("MagicKey 모두 찾기")
        .inner_size(920.0, 600.0)
        .min_inner_size(560.0, 320.0)
        .center()
        .build()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// 창이 처음 뜰 때 찾을 글
#[tauri::command]
fn finder_query(f: State<Finder>) -> AllQuery {
    f.0.lock().unwrap().clone()
}

#[derive(Serialize)]
struct AllOut {
    memos: Vec<MemoHit>,
    found: Found,
    /// 맞는 것 전체 (많으면 비슷한 것부터 일부만 보낸다)
    total: usize,
    indexed: usize,
    building: bool,
}

#[tauri::command]
async fn search_all(text: String, mods: Vec<String>, idx: State<'_, Arc<Index>>, notes: State<'_, Arc<Memos>>) -> Result<AllOut, String> {
    let on = |m: &str| mods.iter().any(|x| x == m);
    let text: String = text.chars().take(200).collect();
    let (memos, memo_more) = memo::search(&notes.list.read().unwrap().clone(), &text, if on("notes") { 500 } else { 0 });
    notes.shown.lock().unwrap().extend(memos.iter().map(|m| m.id.clone()));
    let entries = idx.entries.read().unwrap().clone();
    let files = on("files");
    let found = index::search(&entries, &text, (if on("apps") { 300 } else { 0 }, if files { 1000 } else { 0 }, if files { 3000 } else { 0 }));
    idx.shown.lock().unwrap().extend(found.apps.iter().chain(&found.folders).chain(&found.files).map(|h| h.path.clone()));
    let total = memos.len() + memo_more + found.apps.len() + found.folders.len() + found.files.len() + found.more;
    Ok(AllOut { memos, found, total, indexed: entries.len(), building: idx.building.load(Ordering::SeqCst) })
}

/// 크기 · 고친 때 (보이는 줄만 묻는다) — 찾은 경로만
#[derive(Serialize)]
struct Stat {
    size: Option<u64>,
    /// 1970 부터 ms
    mtime: Option<u64>,
}

#[tauri::command]
async fn file_stats(paths: Vec<String>, idx: State<'_, Arc<Index>>) -> Result<std::collections::HashMap<String, Stat>, String> {
    let shown = idx.shown.lock().unwrap().clone();
    Ok(paths
        .into_iter()
        .take(500)
        .filter(|p| shown.contains(p))
        .map(|p| {
            let m = std::fs::metadata(&p).ok();
            let mtime = m.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64);
            let size = m.filter(|m| m.is_file()).map(|m| m.len());
            (p, Stat { size, mtime })
        })
        .collect())
}

/// 여는 단축키 — 지금 키, 기억할 파일, 키보드 훅을 걸었는가, 못 잡았을 때 창에 띄울 안내
struct Hotkey {
    now: Mutex<Shortcut>,
    file: PathBuf,
    hooked: bool,
    notice: Mutex<Option<String>>,
}

fn default_key() -> Shortcut {
    Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::Space)
}

/// 사람이 읽는 이름: Ctrl+Alt+Space, Ctrl+Shift+K, Alt+1
fn key_label(s: &Shortcut) -> String {
    keyhook::parts(s.mods, Some(s.key)).join("+")
}

/// 창의 기능 캡슐과 같은 것 — 알림 영역 메뉴 '설정' 에서도 켜고 끈다 (id 는 magic.js MODULES 와 같게)
const MODULES: [(&str, &str); 9] = [("memo", "새 메모 (메모킹)"), ("schedule", "일정 추가 (메모킹)"), ("notes", "메모 검색 (메모킹)"), ("opms", "OPMS 검색 (MagicSystem)"), ("apps", "앱 검색"), ("files", "파일 검색"), ("calc", "계산 · 날짜 계산"), ("web", "웹 검색"), ("ai", "웹 AI")];

/// 알림 영역 메뉴에서 글자 · 체크를 바꿔야 하는 줄
struct TrayMenu {
    open: MenuItem<Wry>,
    /// 업데이트 확인 · 설치 (글로 지금 상태를 보인다)
    update: MenuItem<Wry>,
    hotkey: MenuItem<Wry>,
    mods: Vec<CheckMenuItem<Wry>>,
}

// ---------- 자동 업데이트 ----------
//   GitHub Release 의 latest.json 을 본다 (서명이 맞는 설치 파일만). 켜고 1분 뒤 · 6시간마다 조용히 확인하고,
//   새 버전이 있으면 업데이트 창을 띄운다 (바뀐 점 → 받기 · 진행률 → 설치하고 다시 켜기 — 메모킹 업데이트 창과 같은 흐름).
//   알림 영역 메뉴 '업데이트 확인' 도 이 창을 연다

/// 업데이트 창이 그리는 지금 상태
#[derive(Clone, Serialize)]
struct UpdState {
    /// idle · checking · latest · available · downloading · error
    status: &'static str,
    current: &'static str,
    version: Option<String>,
    notes: Option<String>,
    percent: u8,
    message: Option<String>,
    /// 자동 업데이트 정보가 없는 릴리스 — 창이 '릴리스 페이지에서 받기' 를 보인다
    manual: bool,
}

impl Default for UpdState {
    fn default() -> Self {
        UpdState { status: "idle", current: env!("CARGO_PKG_VERSION"), version: None, notes: None, percent: 0, message: None, manual: false }
    }
}

#[derive(Default)]
struct Updates {
    /// 찾아 둔 새 버전 (받기를 누르면 설치)
    found: Mutex<Option<Update>>,
    state: Mutex<UpdState>,
    /// '나중에' 를 누른 버전 — 조용한 확인에서는 창을 다시 띄우지 않는다 (MagicKey 를 다시 켜면 잊음)
    later: Mutex<Option<String>>,
}

/// 상태를 바꾸고 업데이트 창 · 알림 영역 메뉴에 알린다
fn set_update(app: &AppHandle, f: impl FnOnce(&mut UpdState)) -> UpdState {
    let updates = app.state::<Updates>();
    let st = {
        let mut st = updates.state.lock().unwrap();
        f(&mut st);
        st.clone()
    };
    let text = match (st.status, &st.version) {
        ("available", Some(v)) => format!("✨ v{v} 으로 업데이트…"),
        ("downloading", Some(v)) => format!("v{v} 받는 중 {}%", st.percent),
        _ => format!("업데이트 확인… (v{})", st.current),
    };
    let _ = app.state::<TrayMenu>().update.set_text(text);
    let _ = app.emit_to("update", "update:state", &st);
    st
}

/// 새 버전 확인. 조용한 확인은 '확인 중' 을 보이지 않고, 확인하지 못해도 지난 상태를 그대로 둔다
async fn check_update(app: &AppHandle, by_hand: bool) -> UpdState {
    let before = app.state::<Updates>().state.lock().unwrap().clone();
    if before.status == "downloading" {
        return before;
    }
    if by_hand {
        set_update(app, |s| s.status = "checking");
    }
    let found = match app.updater() {
        Ok(u) => u.check().await,
        Err(e) => Err(e),
    };
    match found {
        Ok(Some(u)) => {
            let (version, notes) = (u.version.clone(), u.body.clone());
            *app.state::<Updates>().found.lock().unwrap() = Some(u);
            if let Some(tray) = app.tray_by_id("main") {
                let _ = tray.set_tooltip(Some(format!("MagicKey — 새 버전 v{version} 이 있어요")));
            }
            set_update(app, |s| *s = UpdState { status: "available", version: Some(version), notes, ..UpdState::default() })
        }
        Ok(None) => {
            *app.state::<Updates>().found.lock().unwrap() = None;
            set_update(app, |s| *s = UpdState { status: "latest", ..UpdState::default() })
        }
        Err(_) if !by_hand => set_update(app, |s| *s = before),
        // 릴리스에 latest.json 이 없다 (서명 키 없이 만든 릴리스) — 인터넷 탓이 아니니 손으로 받는 길을 보인다
        Err(tauri_plugin_updater::Error::ReleaseNotFound) => set_update(app, |s| {
            *s = UpdState {
                status: "error",
                message: Some("이 버전은 자동 업데이트 정보가 없어요. 릴리스 페이지에서 새 설치 파일을 받아 실행하면 그대로 덮어 설치돼요".into()),
                manual: true,
                ..UpdState::default()
            };
        }),
        Err(e) => set_update(app, |s| {
            s.status = "error";
            s.manual = false;
            s.message = Some(format!("업데이트를 확인하지 못했어요. 인터넷 연결을 확인하고 다시 눌러 주세요 ({e})"));
        }),
    }
}

/// 업데이트 창 — 이미 있으면 앞으로
fn open_update(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("update") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let _ = webview::window(app, "update", "update.html")
        .title("MagicKey 업데이트")
        .inner_size(460.0, 172.0) // "확인 중" 화면 높이 — 뒤에 update.js fit 이 내용에 맞춘다
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .center()
        .build();
}

#[tauri::command]
fn update_state(u: State<Updates>) -> UpdState {
    u.state.lock().unwrap().clone()
}

#[tauri::command]
async fn update_check(app: AppHandle) -> UpdState {
    check_update(&app, true).await
}

/// 받아서 설치 — 설치 파일이 MagicKey 를 끄고 새 버전을 켠다 (진행률은 update:state 로)
#[tauri::command]
async fn update_install(app: AppHandle) -> Result<(), String> {
    let Some(u) = app.state::<Updates>().found.lock().unwrap().clone() else {
        return Err("받을 새 버전이 없어요. 다시 확인해 주세요".into());
    };
    set_update(&app, |s| {
        s.status = "downloading";
        s.percent = 0;
        s.message = None;
    });
    let (mut got, mut shown) = (0u64, 0u8);
    let done = u
        .download_and_install(
            |chunk, total| {
                got += chunk as u64;
                let p = total.filter(|t| *t > 0).map_or(0, |t| (got * 100 / t).min(100) as u8);
                if p != shown {
                    shown = p;
                    set_update(&app, |s| s.percent = p);
                }
            },
            || {},
        )
        .await;
    if let Err(e) = done {
        set_update(&app, |s| {
            s.status = "error";
            s.message = Some(format!("업데이트하지 못했어요 ({e}). 다시 눌러 주세요"));
        });
        return Err(e.to_string());
    }
    Ok(())
}

/// 릴리스 페이지 (자동 업데이트 정보가 없을 때 손으로 받기)
#[tauri::command]
fn update_page(app: AppHandle) -> Result<(), String> {
    app.opener().open_url("https://github.com/lmg6983-dotcom/MagicKey/releases/latest", None::<&str>).map_err(|e| e.to_string())
}

/// '나중에' — 이 버전은 조용한 확인에서 다시 묻지 않는다
#[tauri::command]
fn update_later(app: AppHandle) {
    let u = app.state::<Updates>();
    *u.later.lock().unwrap() = u.state.lock().unwrap().version.clone();
    if let Some(w) = app.get_webview_window("update") {
        let _ = w.close();
    }
}

/// 알림 영역 아이콘 · 메뉴에 지금 단축키를 쓴다 (못 잡았으면 그렇다고)
fn show_key(app: &AppHandle, s: &Shortcut, ok: bool) {
    let label = key_label(s);
    let menu = app.state::<TrayMenu>();
    let _ = menu.open.set_text(format!("열기\t{label}"));
    let _ = menu.hotkey.set_text(if ok { format!("단축키 바꾸기…\t{label}") } else { format!("단축키 바꾸기…\t{label} (못 잡음)") });
    if let Some(tray) = app.tray_by_id("main") {
        let tip = if ok { format!("MagicKey — {label}") } else { "MagicKey — 단축키를 못 잡았어요. 여기를 눌러 열기".into() };
        let _ = tray.set_tooltip(Some(tip));
    }
}

#[derive(Serialize)]
struct Init {
    web: &'static [web::Site],
    ai: &'static [web::Site],
    notice: Option<String>,
    hotkey: String,
    /// 메모킹 메모를 찾을 수 있는가 (아니면 '메모' 캡슐을 숨긴다)
    memo: bool,
    /// 메모킹 매직키에서 꺼 둔 기능 — 창에서 캡슐을 아직 만지지 않았으면 이대로
    #[serde(rename = "memokingOff")]
    memoking_off: Option<Vec<String>>,
    /// MagicSystem 이 있는가 (아니면 'OPMS' 캡슐을 숨긴다)
    opms: bool,
}

#[tauri::command]
fn init(hk: State<Hotkey>, notes: State<Arc<Memos>>, mo: State<MagicSystem>) -> Init {
    let hotkey = key_label(&hk.now.lock().unwrap());
    Init { web: web::WEB_ENGINES, ai: web::AI_SITES, notice: hk.notice.lock().unwrap().clone(), hotkey, memo: notes.root.is_some(), memoking_off: memo::magic_off(&notes.settings_json()), opms: mo.exe().is_some() }
}

/// 메모 열기 — 메모킹에게 `--open-memo=<id>` 로 (꺼져 있으면 켜면서 연다). 메모킹 실행 파일을 못 찾으면 .md 파일을 기본 앱으로
#[tauri::command]
fn open_memo(app: AppHandle, id: String, notes: State<Arc<Memos>>) -> Result<(), String> {
    if !notes.shown.lock().unwrap().contains(&id) {
        return Err("찾은 메모가 아니에요".into());
    }
    match &notes.exe {
        Some(exe) => std::process::Command::new(exe).arg(format!("--open-memo={id}")).spawn().map(|_| ()).map_err(|e| format!("메모킹을 열지 못했어요: {e}")),
        None => {
            let file = notes.list.read().unwrap().iter().find(|m| m.id == id).map(|m| m.file.clone()).ok_or("메모를 찾지 못했어요")?;
            app.opener().open_path(file.to_string_lossy(), None::<&str>).map_err(|e| format!("열지 못했어요: {e}"))
        }
    }
}

/// 단축키 창 — 알림 영역 메뉴 '단축키 바꾸기' · 매직키 창의 안내에서 연다 (새 키는 키보드 훅으로 받는다: keyhook.rs)
fn open_hotkey(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("hotkey") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let _ = webview::window(app, "hotkey", "hotkey.html")
        .title("MagicKey 단축키")
        .inner_size(440.0, 360.0) // hotkey.js fit 이 내용에 맞춘다
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .center()
        .build();
}

// 창을 만드니 async (open_all 과 같은 까닭)
#[tauri::command]
async fn hotkey_open(app: AppHandle) {
    open_hotkey(&app);
}

#[derive(Serialize, Clone)]
struct KeyInfo {
    parts: Vec<String>,
    key: String,
    problem: Option<String>,
    warn: Option<String>,
}

impl KeyInfo {
    fn of(s: Shortcut) -> Self {
        let (problem, warn) = keyhook::check(&s);
        KeyInfo { parts: keyhook::parts(s.mods, Some(s.key)), key: s.to_string(), problem, warn }
    }
}

#[derive(Serialize)]
struct HotkeyInfo {
    now: KeyInfo,
    /// 추천 — 맨 앞이 기본값
    suggest: Vec<KeyInfo>,
    /// 키보드 훅을 걸었나 (아니면 창이 키를 직접 받고, 다른 프로그램이 먼저 가져가는 키는 못 고른다)
    hooked: bool,
}

/// 창이 직접 받은 키(훅이 없을 때) — 글쇠 이름 · 쓸 수 있는지
#[tauri::command]
fn hotkey_info(key: String) -> Result<KeyInfo, String> {
    key.parse::<Shortcut>().map(KeyInfo::of).map_err(|_| "이 키는 단축키로 쓸 수 없어요".into())
}

#[tauri::command]
fn hotkey_state(hk: State<Hotkey>) -> HotkeyInfo {
    let (ca, cs) = (Modifiers::CONTROL | Modifiers::ALT, Modifiers::CONTROL | Modifiers::SHIFT);
    let suggest = [default_key(), Shortcut::new(Some(Modifiers::ALT), Code::Space), Shortcut::new(Some(cs), Code::Space), Shortcut::new(Some(ca), Code::KeyM)];
    HotkeyInfo { now: KeyInfo::of(*hk.now.lock().unwrap()), suggest: suggest.into_iter().map(KeyInfo::of).collect(), hooked: hk.hooked }
}

/// 새 키 고르기 시작 · 끝 — 고르는 동안 누른 조합은 이 창에만 간다 (hotkey:pressed)
#[tauri::command]
fn hotkey_record(on: bool, window: tauri::WebviewWindow) {
    #[cfg(windows)]
    let hwnd = window.hwnd().ok().map(|h| h.0 as isize);
    #[cfg(not(windows))]
    let hwnd = (window.label() == "hotkey").then_some(0);
    keyhook::record(hwnd.filter(|_| on));
}

/// 단축키 바꾸기 (key = "control+shift+KeyK" 꼴)
#[tauri::command]
fn set_hotkey(app: AppHandle, key: String, hk: State<Hotkey>) -> Result<String, String> {
    let new: Shortcut = key.parse().map_err(|_| "이 키는 단축키로 쓸 수 없어요".to_string())?;
    if let (Some(why), _) = keyhook::check(&new) {
        return Err(why);
    }
    let mut now = hk.now.lock().unwrap();
    let gs = app.global_shortcut();
    if new.id() != now.id() {
        let _ = gs.unregister(*now); // 못 잡고 있던 키면 놓을 것도 없다
    }
    // 전역 단축키는 관리자 권한 창이 앞에 있을 때를 위한 것 — 다른 프로그램이 이미 쓰고 있어도 훅이 연다
    let registered = gs.is_registered(new) || gs.register(new).is_ok();
    keyhook::set_key(&new);
    *now = new;
    *hk.notice.lock().unwrap() = None;
    if let Some(dir) = hk.file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&hk.file, new.to_string()); // 기억 못 해도 지금은 된다
    show_key(&app, &new, hk.hooked || registered);
    Ok(key_label(&new))
}

/// 창에서 캡슐을 눌렀을 때 — 알림 영역 메뉴의 체크도 맞춘다
#[tauri::command]
fn sync_modules(off: Vec<String>, menu: State<TrayMenu>) {
    for item in &menu.mods {
        let id = item.id().as_ref().trim_start_matches("mod:").to_string();
        let _ = item.set_checked(!off.contains(&id));
    }
}

/// 새 메모 (remind: 첫 줄 날짜로 알림도) — 글을 임시 폴더의 magickey-*.txt 로 쓰고 메모킹에게 `--new-memo-file=` 로 넘긴다 (메모 파일은 메모킹만 쓴다)
#[tauri::command]
fn new_memo(text: String, open: bool, remind: bool, notes: State<Arc<Memos>>) -> Result<String, String> {
    let (Some(exe), true) = (&notes.exe, notes.can_make.load(Ordering::SeqCst)) else {
        return Err("메모킹을 업데이트하면 새 메모를 만들 수 있어요".into());
    };
    let text = text.trim();
    if text.is_empty() || text.len() > 1024 * 1024 {
        return Err("메모로 만들 글이 없어요".into());
    }
    let file = hand_off(text)?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg(format!("--new-memo-file={}", file.display()));
    if open {
        cmd.arg("--open-new");
    }
    if remind {
        cmd.arg("--remind"); // 메모킹이 첫 줄의 날짜를 읽어 알림을 맞춘다
    }
    cmd.spawn().map_err(|e| {
        let _ = std::fs::remove_file(&file);
        format!("메모킹을 열지 못했어요: {e}")
    })?;
    Ok(if open { String::new() } else { "메모킹에 새 메모를 만들었어요".into() })
}

/// 메모킹에게 넘길 글을 임시 폴더의 magickey-*.txt 로 (메모킹(Node)과 같은 임시 폴더: TEMP 먼저 — Rust 의 temp_dir 은 TMP 먼저라, 둘이 다른 PC 에서 메모킹이 파일을 거절한다)
fn hand_off(text: &str) -> Result<PathBuf, String> {
    let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let tmp = std::env::var_os("TEMP").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let file = tmp.join(format!("magickey-{}-{nanos}.txt", std::process::id()));
    std::fs::write(&file, text).map_err(|e| format!("글을 넘기지 못했어요: {e}"))?;
    Ok(file)
}

/// "일정 추가" — 첫 줄을 메모킹에게 넘겨 일정 탭 빠른 추가와 같게 일정만 만든다 (메모킹이 Windows 알림으로 알린다)
///   옛 메모킹(--new-schedule-file 을 모름)이면 알림 맞춰 저장 (메모 + 알림)으로 대신
#[tauri::command]
fn new_schedule(text: String, notes: State<Arc<Memos>>) -> Result<String, String> {
    if !notes.can_schedule.load(Ordering::SeqCst) {
        return new_memo(text, false, true, notes).map(|_| "메모킹에 알림 맞춘 메모를 만들었어요 (메모킹을 업데이트하면 일정만 만들어요)".into());
    }
    let Some(exe) = &notes.exe else { return Err("메모킹을 찾지 못했어요".into()) };
    let line = text.lines().next().unwrap_or("").trim();
    if line.is_empty() {
        return Err("일정으로 만들 글이 없어요".into());
    }
    let file = hand_off(line)?;
    std::process::Command::new(exe).arg(format!("--new-schedule-file={}", file.display())).spawn().map_err(|e| {
        let _ = std::fs::remove_file(&file);
        format!("메모킹을 열지 못했어요: {e}")
    })?;
    Ok("메모킹에 일정을 만들었어요".into())
}

/// 찾은 메모의 본문 복사 (읽는 글자만) — 잠근 메모는 메모킹에서 열어야
#[tauri::command]
fn copy_memo(app: AppHandle, id: String, notes: State<Arc<Memos>>) -> Result<String, String> {
    if !notes.shown.lock().unwrap().contains(&id) {
        return Err("찾은 메모가 아니에요".into());
    }
    let list = notes.list.read().unwrap();
    let m = list.iter().find(|m| m.id == id).ok_or("메모를 찾지 못했어요")?;
    if m.locked {
        return Err("잠긴 메모는 메모킹에서 열어 복사해 주세요".into());
    }
    let text = if m.body().trim().is_empty() { m.title.clone() } else { m.body().to_string() };
    app.clipboard().write_text(text).map(|_| "메모 내용을 복사했어요".into()).map_err(|e| e.to_string())
}

/// 찾은 줄의 할 일: open (열기 · 실행) · reveal (폴더 열기) · copyPath (경로 복사)
#[tauri::command]
fn act(app: AppHandle, action: String, path: String, idx: State<Arc<Index>>) -> Result<String, String> {
    if !idx.shown.lock().unwrap().contains(&path) {
        return Err("찾은 결과가 아니에요".into());
    }
    let err = |e: &dyn std::fmt::Display| format!("열지 못했어요: {e}");
    match action.as_str() {
        "open" => app.opener().open_path(&path, None::<&str>).map(|_| String::new()).map_err(|e| err(&e)),
        "reveal" => app.opener().reveal_item_in_dir(&path).map(|_| String::new()).map_err(|e| err(&e)),
        "copyPath" => app.clipboard().write_text(path).map(|_| "경로를 복사했어요".into()).map_err(|e| err(&e)),
        // 파일 · 폴더 그대로 (탐색기 · 바탕화면 · 메신저에 붙여 넣기 — Electron 매직키의 "파일 복사")
        "copyFile" => {
            // 클립보드 내용을 이 값이 살아 있는 동안 내어 주는 OS 가 있다 — 한 번 만들어 둔다
            static CLIP: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);
            let mut clip = CLIP.lock().unwrap();
            if clip.is_none() {
                *clip = arboard::Clipboard::new().ok();
            }
            let folder = std::path::Path::new(&path).is_dir();
            let ok = clip.as_mut().is_some_and(|c| c.set().file_list(&[PathBuf::from(&path)]).is_ok());
            if ok { Ok(if folder { "폴더를 복사했어요".into() } else { "파일을 복사했어요".into() }) } else { Err("복사하지 못했어요".into()) }
        }
        _ => Err("모르는 할 일이에요".into()),
    }
}

/// 찾은 파일 · 폴더를 끌어 놓기 시작 (탐색기 · 바탕화면으로 복사 — drag.rs). 찾은 결과의 경로만
#[tauri::command]
fn drag_out(app: AppHandle, window: tauri::WebviewWindow, path: String, idx: State<Arc<Index>>) -> Result<(), String> {
    if !idx.shown.lock().unwrap().contains(&path) {
        return Err("찾은 결과가 아니에요".into());
    }
    let p = PathBuf::from(&path);
    if !p.exists() {
        return Err("파일이 없어졌어요".into());
    }
    #[cfg(windows)]
    let hwnd = window.hwnd().map(|h| h.0 as isize).unwrap_or_default();
    #[cfg(not(windows))]
    let hwnd = { let _ = window; 0 };
    drag::start(&app, hwnd, p);
    Ok(())
}

#[tauri::command]
fn copy(app: AppHandle, text: String) -> Result<String, String> {
    app.clipboard().write_text(text).map(|_| "복사했어요".into()).map_err(|e| e.to_string())
}

/// 웹 검색 · AI 에게 묻기 · 사이트 열기 — 주소는 여기서 만든다 (창이 보낸 주소를 그대로 열지 않게)
#[tauri::command]
fn open_web(app: AppHandle, kind: String, site: String, text: String) -> Result<String, String> {
    let (url, paste, name) = match kind.as_str() {
        "site" => (web::site_url(&text).ok_or("사이트 주소가 아니에요")?, false, ""),
        "web" | "ai" => {
            let list = if kind == "web" { web::WEB_ENGINES } else { web::AI_SITES };
            let l = web::site_link(list, &site, &text).ok_or("모르는 사이트예요")?;
            (l.url, l.paste, l.name)
        }
        _ => return Err("모르는 할 일이에요".into()),
    };
    // 주소로 질문을 넘길 수 없는 사이트(Gemini)는 질문을 복사해 두고 연다
    if paste {
        app.clipboard().write_text(text.trim()).map_err(|e| e.to_string())?;
    }
    app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())?;
    Ok(if paste { format!("{name}를 열었어요. 질문을 복사해 두었으니 Ctrl+V 로 붙여 넣어요") } else { String::new() })
}

/// 한글 입력기 되살리기 (magic.js): 키를 쳤는데 조합이 시작되지 않았다 — 웹뷰의 입력기 연결이 깨진 것 (tauri-apps/wry#1908).
///   창(웹뷰의 부모)에 포커스를 돌려 주면 WM_SETFOCUS 로 웹뷰가 포커스를 다시 받으며(patches/wry, 활성화 뒤로 미룸) 연결을 새로 맺는다
#[tauri::command]
fn ime_refocus(window: tauri::WebviewWindow) {
    #[cfg(windows)]
    if let Ok(h) = window.hwnd() {
        let host = h.0 as isize;
        let _ = window.with_webview(move |_| unsafe {
            windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(host as windows_sys::Win32::Foundation::HWND);
        });
    }
    #[cfg(not(windows))]
    let _ = window;
}

#[tauri::command]
fn hide(app: AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        hide_main(&w);
    }
}

/// 매직키 창이 뜬 뒤 정말 맨 앞에 왔나 — 와 본 창만 '다른 곳을 누르면 숨는다'.
///   띄우는 중에는 포커스를 받기도 전에 잃었다는 신호가 먼저 올 수 있다 (그것으로 숨기면 단축키를 눌러도 아무것도 안 뜬다)
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// 이 창이 지금 맨 앞(키 입력을 받는 창)인가 — Windows 에 직접 묻는다.
///   is_focused 는 창 자신이 포커스를 가졌는지를 보는데, 글을 치는 동안 포커스는 창 안의 웹뷰에 있다 — 그래서 떠 있는 창을
///   '앞에 없다' 고 보고 단축키로 닫지 못했다
fn is_front(w: &tauri::WebviewWindow) -> bool {
    #[cfg(windows)]
    return w.hwnd().is_ok_and(|h| front::is_front(h.0 as isize));
    #[cfg(not(windows))]
    return w.is_focused().unwrap_or(false);
}

fn hide_main(w: &tauri::WebviewWindow) {
    ACTIVE.store(false, Ordering::SeqCst);
    let _ = w.hide();
    webview::hidden(w); // 매직키는 거의 늘 숨어 있다 — 숨은 동안 메모리를 낮춘다
}

/// 매직키 창이 포커스를 얻었다 · 잃었다 — 정말 다른 창이 앞에 왔을 때만 숨긴다
fn main_focus(app: &AppHandle, focused: bool) {
    let Some(w) = app.get_webview_window("main") else { return };
    let front = is_front(&w);
    if focused {
        if front {
            ACTIVE.store(true, Ordering::SeqCst); // 늦게라도(눌러서) 앞에 왔다
        }
    } else if ACTIVE.load(Ordering::SeqCst) && !(cfg!(windows) && front) {
        hide_main(&w);
    }
}

/// 여는 단축키가 눌렸다 — 키보드 훅 · 전역 단축키 어느 쪽에서 왔든 여기로
pub(crate) fn hotkey_pressed(app: &AppHandle) {
    // 한 번 누른 것을 둘 다 받았으면 한 번만 (열렸다 바로 닫히지 않게)
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < Duration::from_millis(300)) {
            return;
        }
        *last = Some(Instant::now());
    }
    // 단축키 창이 앞에 있으면 열지 않는다 — 새 키를 고른 뒤 저장하기 전에 지금 키를 눌러도 매직키가 튀어나오지 않게.
    //   대신 그 키를 단축키 창에 넘긴다: 지금 단축키는 전역 단축키(또는 기록 중이 아닌 훅)가 먼저 가져가 창에 닿지 않는다 —
    //   넘기지 않으면 Ctrl · Alt 까지만 보이고 Space 가 안 눌린 것처럼 보였다 (기록 중일 때만 창이 받는다)
    if app.get_webview_window("hotkey").is_some_and(|h| is_front(&h)) {
        let now = *app.state::<Hotkey>().now.lock().unwrap_or_else(|e| e.into_inner());
        let _ = app.emit_to("hotkey", "hotkey:pressed", KeyInfo::of(now));
        return;
    }
    toggle(app);
}

/// 숨어 있으면 띄우고, 떠 있으면 숨긴다
fn toggle(app: &AppHandle) {
    let Some(w) = app.get_webview_window("main") else { return };
    if w.is_visible().unwrap_or(false) && is_front(&w) {
        hide_main(&w);
        return;
    }
    show_main(app);
}

/// 매직키 창을 띄워 맨 앞으로 (떠 있는데 뒤에 있으면 앞으로만)
fn show_main(app: &AppHandle) {
    let Some(w) = app.get_webview_window("main") else { return };
    ACTIVE.store(false, Ordering::SeqCst);
    webview::showing(&w);
    let was_front = w.is_visible().unwrap_or(false) && is_front(&w);
    let _ = w.show();
    #[cfg(windows)]
    {
        if !w.hwnd().is_ok_and(|h| front::bring(h.0 as isize)) {
            let _ = w.set_focus(); // 입력을 붙이지 못했으면 tao 의 방법(Alt 를 눌렀다 떼고 앞으로)으로
        }
    }
    #[cfg(not(windows))]
    let _ = w.set_focus();
    let front = is_front(&w);
    ACTIVE.store(front, Ordering::SeqCst);
    // 창이 이미 앞에 있었으면 포커스가 웹뷰로 넘어가지 않을 수 있다 — 바로 글을 칠 수 있게 웹뷰에 준다.
    //   방금 앞으로 가져온 창에는 하지 않는다: 활성화가 끝나기 전에 웹뷰로 포커스를 옮기면(MoveFocus) WebView2 의 입력기 연결이 깨져
    //   한글 조합 창이 입력칸과 떨어져 화면 왼쪽 위에 떴다 (tauri-apps/wry#1908). 그때는 활성화가 보낸 WM_SETFOCUS 로 웹뷰가 받는다
    if cfg!(windows) && front && was_front {
        let _ = AsRef::<tauri::Webview>::as_ref(&w).set_focus();
    }
    let _ = w.emit("magic:show", ());
    let idx = app.state::<Arc<Index>>();
    idx.shown.lock().unwrap().clear();
    idx.touch();
    idx.quick();
    let notes = app.state::<Arc<Memos>>();
    notes.shown.lock().unwrap().clear();
    notes.touch();
}

fn main() {
    drag::init(); // 파일 끌어 놓기(OLE) — 창의 끌어 놓기 설정과 상관없이
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show_main(app))) // 두 번 켜면 이미 켜진 창을 띄운다
        // 찾은 앱 · 파일 · 폴더의 실제 아이콘 (shellicon.rs) — 셸 COM 은 STA 가 필요해 요청마다 따로 스레드에서
        .register_asynchronous_uri_scheme_protocol("fileicon", |_ctx, req, responder| {
            let path = shellicon::path_of(req.uri().path());
            std::thread::spawn(move || {
                let res = match shellicon::png(&path) {
                    Some(bytes) => tauri::http::Response::builder().header("Content-Type", "image/png").header("Cache-Control", "max-age=86400").body(bytes),
                    None => tauri::http::Response::builder().status(404).body(Vec::new()),
                };
                responder.respond(res.unwrap_or_else(|_| tauri::http::Response::new(Vec::new())));
            });
        })
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _, e| {
                    // 훅이 삼킨 키는 보통 여기 오지 않는다 — 혹시 둘 다 받아도 hotkey_pressed 가 한 번만 연다
                    if e.state() == ShortcutState::Pressed {
                        hotkey_pressed(app);
                    }
                })
                .build(),
        )
        .setup(|app| {
            // 매직키 창 (tauri.conf.json 의 main) — 다른 창과 같은 브라우저 인자로 여기서 만든다
            webview::hidden(&webview::from_config(app.handle(), "main")?);
            let dir = app.path().app_local_data_dir()?;
            let notes = Memos::find(app.handle());
            app.manage(Index::new(dir.join("index.tsv"), hot_dirs(notes.root.as_ref()), app.handle().clone()));
            let has_memo = notes.root.is_some();
            app.manage(notes);
            let cfg = app.path().config_dir().ok();
            let mo = MagicSystem { memoking: cfg.as_ref().map(|d| d.join("MemoKing").join("settings.json")), config: cfg };
            let has_opms = mo.exe().is_some();
            app.manage(mo);

            let file = dir.join("hotkey.txt");
            // 내가 바꾼 키 > 메모킹 매직키에서 쓰던 키 > Ctrl+Alt+Space
            let memoking = app.state::<Arc<Memos>>().settings_json();
            let hotkey = std::fs::read_to_string(&file)
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .or_else(|| memo::magic_key(&memoking)?.parse().ok())
                .filter(|s| keyhook::check(s).0.is_none())
                .unwrap_or_else(default_key);
            let hooked = keyhook::start(app.handle().clone(), &hotkey);
            app.manage(Hotkey { now: Mutex::new(hotkey), file, hooked, notice: Mutex::default() });

            // 알림 영역 ✦ — 왼쪽 클릭: 열기 · 오른쪽 클릭: 메뉴 (설정은 여기에만, 창은 깔끔하게)
            let open = MenuItem::with_id(app, "open", "열기", true, None::<&str>)?;
            let hotkey_item = MenuItem::with_id(app, "hotkey", "단축키 바꾸기…", true, None::<&str>)?;
            let mods = MODULES
                .iter()
                .filter(|(id, _)| match *id {
                    "memo" | "schedule" | "notes" => has_memo, // 메모킹이 없으면 메모 · 일정 줄도 없다
                    "opms" => has_opms,
                    _ => true,
                })
                .map(|(id, name)| CheckMenuItem::with_id(app, format!("mod:{id}"), name, true, *id != "opms", None::<&str>))
                .collect::<tauri::Result<Vec<_>>>()?;
            let auto_file = dir.join("autostart.txt");
            autostart::keep(&auto_file);
            let auto_item = CheckMenuItem::with_id(app, "autostart", "Windows 시작할 때 켜기", true, autostart::is_on(), None::<&str>)?;
            let reindex = MenuItem::with_id(app, "reindex", "파일 목록 새로 만들기", true, None::<&str>)?;
            let update = MenuItem::with_id(app, "update", format!("업데이트 확인… (v{})", env!("CARGO_PKG_VERSION")), true, None::<&str>)?;
            let sep = || PredefinedMenuItem::separator(app);
            let feats = Submenu::with_items(app, "기능", true, &mods.iter().map(|m| m as &dyn tauri::menu::IsMenuItem<Wry>).collect::<Vec<_>>())?;
            let settings = Submenu::with_items(app, "설정", true, &[&hotkey_item, &feats, &sep()?, &auto_item, &reindex, &sep()?, &update])?;
            let quit = MenuItem::with_id(app, "quit", "끝내기", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &sep()?, &settings, &sep()?, &quit])?;
            app.manage(TrayMenu { open, update, hotkey: hotkey_item, mods });
            app.manage(Updates::default());
            app.manage(Finder::default());
            // 켜고 1분 뒤 · 그 뒤 6시간마다 조용히 확인 (로그인 직후 네트워크가 늦게 잡혀도 되게) — 새 버전이면 창을 띄운다 ('나중에' 한 버전은 빼고)
            let h = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(60));
                loop {
                    let st = tauri::async_runtime::block_on(check_update(&h, false));
                    if st.status == "available" && *h.state::<Updates>().later.lock().unwrap() != st.version {
                        open_update(&h);
                    }
                    std::thread::sleep(Duration::from_secs(6 * 3600));
                }
            });
            TrayIconBuilder::with_id("main")
                .icon(app.default_window_icon().cloned().ok_or("아이콘이 없어요")?)
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(move |app, e| match e.id.as_ref() {
                    "open" => show_main(app),
                    "hotkey" => open_hotkey(app),
                    "autostart" => {
                        let on = auto_item.is_checked().unwrap_or(false); // 누르면 체크가 먼저 바뀌어 온다
                        if let Err(e) = autostart::set(&auto_file, on) {
                            eprintln!("자동 실행을 바꾸지 못했어요: {e}");
                        }
                        let _ = auto_item.set_checked(autostart::is_on()); // 바꾸지 못했어도 체크는 실제대로
                    }
                    "reindex" => {
                        let idx = app.state::<Arc<Index>>();
                        *idx.built.lock().unwrap() = None;
                        idx.touch();
                    }
                    "quit" => app.exit(0),
                    "update" => {
                        open_update(app);
                        // 찾아 둔 새 버전이 없으면 창을 연 김에 확인 (받는 중이면 그대로)
                        if app.state::<Updates>().found.lock().unwrap().is_none() {
                            let a = app.clone();
                            tauri::async_runtime::spawn(async move { check_update(&a, true).await });
                        }
                    }
                    id => {
                        if let Some(m) = id.strip_prefix("mod:") {
                            let on = app.state::<TrayMenu>().mods.iter().find(|i| i.id().as_ref() == id).and_then(|i| i.is_checked().ok());
                            let _ = app.emit("magic:module", (m, on.unwrap_or(true)));
                        }
                    }
                })
                .on_tray_icon_event(|tray, e| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                        toggle(tray.app_handle());
                    }
                })
                .build(app)?;

            // 키보드 훅이 먼저 본다 (다른 프로그램 · 입력기가 가로채지 못하게). 전역 단축키는 관리자 권한 창이 앞에 있을 때를 위한 것 —
            //   둘 다 못 잡았을 때만 창을 띄워 알린다
            let registered = app.global_shortcut().register(hotkey).is_ok();
            show_key(app.handle(), &hotkey, hooked || registered);
            if !hooked && !registered {
                *app.state::<Hotkey>().notice.lock().unwrap() = Some(format!("{} 를 다른 프로그램이 쓰고 있어요. 여기를 눌러 다른 키로 바꾸세요", key_label(&hotkey)));
                show_main(app.handle());
            }
            Ok(())
        })
        .on_window_event(|w, e| {
            match (e, w.label()) {
                (WindowEvent::Focused(focused), "main") => main_focus(w.app_handle(), *focused), // 다른 곳을 누르면 숨는다 (업데이트 · 단축키 창은 그대로)
                (WindowEvent::Destroyed, "hotkey") => keyhook::record(None), // (창이 앞에 있을 때만 받는 것은 훅이 본다)
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![query, init, set_hotkey, hotkey_open, hotkey_state, hotkey_info, hotkey_record, open_all, finder_query, search_all, file_stats, sync_modules, open_memo, new_memo, new_schedule, copy_memo, open_opms, opms_auto, act, drag_out, copy, open_web, hide, ime_refocus, update_state, update_check, update_install, update_later, update_page])
        .run(tauri::generate_context!())
        .expect("MagicKey 를 켜지 못했어요");
}
