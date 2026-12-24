//! Keep Steam prompts inside Aster. Only a recognized choice explicitly
//! selected by the player can be sent to a verified Steam dialog, with one
//! exception: while Steam itself says it is showing its notices for this
//! game's launch, a notice about this game whose only way on is to play or to
//! close it is answered by Aster, as anyone would (see `automatic`, a list of
//! what is allowed; everything else is the player's). Nothing that accepts
//! terms, picks a save, buys, installs, removes or changes a setting is ever
//! answered that way, and a box that was closed is repeated as an Aster notice.
//!
//! Any other Steam window that shows up during a launch is brought in front of
//! the launch scene, focused, with the controller driving it; the launch goes on
//! once it closes. A launch is never given up only because Steam asked something.

use std::sync::{
    atomic::{AtomicIsize, Ordering},
    mpsc, Mutex, OnceLock,
};
use std::time::{Duration, Instant};

use crate::failure::{self, Code};
use crate::steam_dialog_uia::{Failure, Snapshot, Target, Worker};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Webview};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    UI::{
        WindowsAndMessaging::{
            EnumWindows, GetLastActivePopup, GetWindowTextW,
            GetWindowThreadProcessId, IsWindowVisible,
        },
    },
};

/// Steam window behind the Aster prompt. Never route controller input to it.
static FRAMED: AtomicIsize = AtomicIsize::new(0);

pub fn framed() -> Option<HWND> {
    let hwnd = FRAMED.load(Ordering::Acquire);
    (hwnd != 0).then_some(hwnd as HWND)
}

const PROBE_INTERVAL: Duration = Duration::from_millis(300);
const ANSWER_CONFIRMATION: Duration = Duration::from_secs(3);
/// Steam draws a question a moment after opening its window (Assassin's Creed Revelations, 23 Dec: read at
/// once, it was still empty and Steam's own window came up). It is read again for this long before that.
const READ_PATIENCE: Duration = Duration::from_secs(4);
/// The current Steam draws its windows without telling accessibility anything. When its page can't be asked
/// either, the player is not kept waiting for an answer that won't come.
const BLIND_PATIENCE: Duration = Duration::from_millis(1500);
static WORKER: OnceLock<Worker> = OnceLock::new();
static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Phase {
    Checking,
    Proxy,
    /// Aster is answering a plain notice itself (see `automatic`).
    Auto,
    /// Steam's own window is in front of the launch scene, driven by the controller.
    Native,
    Fallback,
    License,
    Closed,
}

/// At most this many notices are answered automatically in one launch, so two windows that keep
/// opening each other never loop.
const AUTO_LIMIT: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Notice {
    id: String,
    launch: u64,
    phase: Phase,
    prompt: Option<Snapshot>,
    responding: bool,
}

struct Active {
    notice: Notice,
    // A license can be reported by the launch log even with Steam minimized.
    target: Option<Target>,
    answer_by: Option<Instant>,
    /// Answers Steam's window did not take.
    refused: u8,
}

/// For the guide and cursor routers: Steam's window drives with the controller only while it is
/// shown in front of the launch scene for the player to answer (Phase::Native).
pub(crate) fn controller_target(window: HWND) -> Option<u64> {
    if window.is_null() || FRAMED.load(Ordering::Acquire) != window as isize { return None; }
    let (launch, phase) = ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        .map(|state| (state.notice.launch, state.notice.phase))?;
    if !player_drives(window as isize, FRAMED.load(Ordering::Acquire), phase) { return None; }
    crate::launch_curtain::accepts_steam_prompt(launch).then_some(launch)
}

/// The pad drives a Steam window only when it is the one this launch holds and it has been handed
/// to the player. While Aster reads it, answers it or shows its own frame, the window gets nothing.
fn player_drives(window: isize, framed: isize, phase: Phase) -> bool {
    window != 0 && window == framed && phase == Phase::Native
}

pub(crate) enum Mode {
    None,
    Covered(HWND),
    /// Steam's own window, to be put in front of the launch scene and focused.
    Shown(HWND),
}

impl Mode {
    /// A Steam question is open, in Aster's frame or in Steam's own window.
    pub(crate) fn holds(&self) -> bool {
        !matches!(self, Mode::None)
    }
}

pub struct Frame {
    app: AppHandle,
    id: String,
    game: String,
    launch: u64,
    target: Option<Target>,
    next_probe: Instant,
    probe: Option<mpsc::Receiver<Result<Snapshot, Failure>>>,
    blocked: bool,
    settled: Option<(Target, Instant)>,
    /// Since when the window in front is being read.
    reading: Instant,
    /// Notices answered automatically in this launch.
    answered: u32,
    /// Steam's own log says this game's launch is at its notices right now.
    at_notices: bool,
    /// Steam's own log says it is asking how to start this game.
    asks_options: bool,
    /// The player chose for good, in the game's Properties, how this game starts: only then does Aster
    /// answer Steam's question about it. Otherwise Steam's own window asks (Andrea, 24 Dec).
    preset: bool,
}

impl Frame {
    pub fn new(app: &AppHandle, id: &str, game: &str, launch: u64) -> Self {
        let preset = app.state::<crate::store::AppState>().user.lock().unwrap_or_else(|e| e.into_inner()).settings.aster.as_ref()
            .and_then(|prefs| prefs.get("steamLaunchWays")).and_then(|ways| ways.get(id))
            .and_then(|way| way.get("always")).is_some_and(|always| always.is_string());
        Self {
            preset,
            app: app.clone(),
            id: id.into(),
            game: game.into(),
            launch,
            target: None,
            next_probe: Instant::now(),
            probe: None,
            blocked: false,
            settled: None,
            reading: Instant::now(),
            answered: 0,
            at_notices: false,
            asks_options: false,
        }
    }

    /// Told on every poll of Steam's log: whether Steam is at the notices of this game's launch
    /// (its ShowInterstitials task). Only then may Aster answer a plain notice by itself.
    pub fn steam_at_notices(&mut self, at_notices: bool) {
        self.at_notices = at_notices;
    }

    /// Told on every poll of Steam's log: whether Steam is asking how to start this game. Only then is its
    /// window read through Steam's page.
    pub fn steam_asks_options(&mut self, asks: bool) {
        self.asks_options = asks;
    }

    // Do not probe Steam's UI while a license or key request is active. A license
    // is read by Aster's own reader; a product key, or any question in a Steam
    // window Aster can't read, goes to that window itself, in front and driven by
    // the controller. Only with no window at all does the frame explain the wait.
    pub fn block(&mut self, client: Option<HWND>, license: bool) -> Mode {
        let phase = if license { Phase::License } else if client.is_some() { Phase::Native } else { Phase::Fallback };
        if !self.blocked {
            self.release();
            self.blocked = true;
        }
        let window = client.unwrap_or(std::ptr::null_mut());
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        if active.as_ref().is_some_and(|s| s.notice.launch > self.launch) { return Mode::None; }
        if let Some(hwnd) = client { FRAMED.store(hwnd as isize, Ordering::Release); }
        if !active.as_ref().is_some_and(|s| s.notice.launch == self.launch && s.notice.phase == phase) {
            let notice = Notice { id: self.id.clone(), launch: self.launch, phase, prompt: None, responding: false };
            *active = Some(Active { notice: notice.clone(), target: None, answer_by: None, refused: 0 });
            publish(&self.app, &notice);
            if phase == Phase::Native {
                failure::log("INFO", Code::SteamPromptUnanswered,
                    &format!("launch {}: Steam window \"{}\" shown in front for the player", self.id, caption(window)));
            }
        }
        if phase == Phase::Native { Mode::Shown(window) } else { Mode::Covered(window) }
    }

    pub fn awaiting_response(&self) -> bool {
        self.blocked || self.target.is_some()
    }

    /// No Steam window is held yet: nothing was asked, or the wait is explained without one.
    pub fn without_window(&self) -> bool {
        self.target.is_none() && FRAMED.load(Ordering::Acquire) == 0
    }

    pub fn advance(&mut self, candidate: Option<HWND>) -> Mode {
        if self.blocked && candidate.is_none() { return Mode::Covered(std::ptr::null_mut()); }
        if self.blocked { self.release(); }
        let target = candidate
            .and_then(|hwnd| {
                self.target
                    .filter(|target| target.hwnd == hwnd as isize && target.is_live())
                    .or_else(|| steam_target(hwnd, self.launch))
            })
            .or(self.target);
        let Some(target) = target.filter(|target| target.is_live()) else {
            self.release();
            if candidate.is_some() { return self.block(candidate, false); }
            return Mode::None;
        };
        if self
            .settled
            .is_some_and(|(previous, until)| previous == target && Instant::now() < until)
        {
            return Mode::Covered(target.hwnd as HWND);
        }
        let launch = self.launch;
        let mut active = ACTIVE.lock().unwrap();
        if self.target != Some(target) {
            self.probe = None;
            self.target = Some(target);
            self.next_probe = Instant::now();
            self.reading = self.next_probe;
            let notice = Notice {
                id: self.id.clone(),
                launch: self.launch,
                phase: Phase::Checking,
                prompt: None,
                responding: false,
            };
            FRAMED.store(target.hwnd, Ordering::Release);
            *active = Some(Active {
                notice: notice.clone(),
                target: Some(target),
                answer_by: None,
                refused: 0,
            });
            publish(&self.app, &notice);
        }
        let Some(state) = active.as_mut().filter(|state| state.target == Some(target)) else {
            return Mode::None;
        };
        let now = Instant::now();
        if state.answer_by.is_some_and(|until| now >= until) {
            // Steam didn't take the answer: its window is the player's to answer.
            native(state, &self.id, "answer not confirmed");
            publish(&self.app, &state.notice);
        }
        if state.notice.phase == Phase::Native {
            self.probe = None;
            return Mode::Shown(target.hwnd as HWND);
        }
        if state.notice.phase == Phase::Fallback {
            self.probe = None;
            return Mode::Covered(target.hwnd as HWND);
        }
        if let Some(result) = self.probe.as_ref().and_then(|rx| match rx.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(Failure::ProviderUnavailable)),
            Err(mpsc::TryRecvError::Empty) => None,
        }) {
            self.probe = None;
            let before = state.notice.clone();
            match result {
                Ok(prompt) if launching(&prompt) => {
                    if self.settled.is_none() { failure::log("INFO", Code::SteamPromptUnanswered, &format!("launch {}: Steam's starting card kept out of sight", self.id)); }
                    self.settled = Some((target, now + Duration::from_secs(3)));
                    drop(active);
                    self.release();
                    return Mode::Covered(target.hwnd as HWND);
                }
                // How to start the game is asked by Steam's own window, in front and driven by the pad.
                Ok(prompt) if !self.preset && !cloud_title(&normalized(&prompt.title))
                    && (crate::steam_update_client::options::owns(prompt.version) || recognized(&prompt, &self.game)) => {
                    native(state, &self.id, "Steam asks how to start the game");
                }
                Ok(prompt) if crate::steam_update_client::options::owns(prompt.version) || recognized(&prompt, &self.game) => {
                    let changed = state.notice.prompt.as_ref().is_none_or(|old| {
                        old.title != prompt.title
                            || old.text != prompt.text
                            || old.controls != prompt.controls
                    });
                    if !state.notice.responding || changed {
                        state.notice.phase = Phase::Proxy;
                        state.notice.prompt = Some(prompt);
                        state.notice.responding = false;
                        state.answer_by = None;
                    }
                }
                Ok(prompt) => {
                    let changed = state.notice.prompt.as_ref().is_none_or(|old| {
                        old.title != prompt.title || old.text != prompt.text || old.controls != prompt.controls
                    });
                    // The notice being answered is still there: wait for Steam until answer_by.
                    if state.notice.phase != Phase::Auto || changed {
                        match automatic(&prompt, &self.game, self.at_notices).filter(|_| self.answered < AUTO_LIMIT) {
                            Some(answer) => {
                                self.answered += 1;
                                let control = answer.control();
                                let (version, choice) = (prompt.version, control.id);
                                failure::log("INFO", Code::SteamNoticeAnswered, &format!(
                                    "launch {}: Steam notice \"{}\" answered with \"{}\": {}",
                                    self.id, prompt.title, control.name, said(&prompt, 240)));
                                // A box that is only closed is repeated as an Aster notice, so what it
                                // said is not lost.
                                let closed = matches!(answer, Answer::Close(_)).then(|| said(&prompt, MAX_SAID));
                                let (app, id, name) = (self.app.clone(), self.id.clone(), self.game.clone());
                                state.notice.phase = Phase::Auto;
                                state.notice.prompt = Some(prompt);
                                state.notice.responding = true;
                                state.answer_by = Some(now + ANSWER_CONFIRMATION);
                                std::thread::spawn(move || {
                                    if !crate::launch_curtain::accepts_steam_prompt(launch) { return; }
                                    let answered = respond(launch, version, choice).is_ok();
                                    if let Some(text) = closed.filter(|_| answered) {
                                        let _ = app.emit_to("main", "game-message-closed", Closed { game_id: &id, name: &name, text: &text });
                                    }
                                });
                            }
                            None => {
                                let why = if cloud_title(&normalized(&prompt.title)) {
                                    format!("{}: its save choices can't be told apart", prompt.title)
                                } else { prompt.title.clone() };
                                native(state, &self.id, &why);
                            }
                        }
                    }
                }
                Err(Failure::NoDialog) if matches!(state.notice.phase, Phase::Proxy | Phase::Auto) => {
                    self.settled = Some((target, now + Duration::from_secs(1)));
                    drop(active);
                    self.release();
                    return Mode::Covered(target.hwnd as HWND);
                }
                // Steam's own «the game is starting» card asks nothing: it stays behind the launch scene.
                Err(_) if launching_caption(&normalized(&caption(target.hwnd as HWND))) => {
                    if self.settled.is_none() { failure::log("INFO", Code::SteamPromptUnanswered, &format!("launch {}: Steam's starting card kept out of sight", self.id)); }
                    self.settled = Some((target, now + Duration::from_secs(3)));
                    drop(active);
                    self.release();
                    return Mode::Covered(target.hwnd as HWND);
                }
                Err(error) if state.notice.phase == Phase::Checking && now.duration_since(self.reading) < if self.asks_options && (!self.preset || !crate::steam_update_client::available()) { BLIND_PATIENCE } else { READ_PATIENCE }
                    && crate::steam_dialog_uia::still_drawing(error) => {
                    self.next_probe = now + PROBE_INTERVAL;
                }
                Err(error) => {
                    let why = if error == Failure::Unsupported { format!("not readable: {}", crate::steam_dialog_uia::why_unsupported()) }
                        else { format!("not readable ({error:?})") };
                    native(state, &self.id, &why);
                }
            }
            if state.notice != before {
                publish(&self.app, &state.notice);
            }
            if state.notice.phase == Phase::Native { return Mode::Shown(target.hwnd as HWND); }
        }
        if self.probe.is_none()
            && matches!(state.notice.phase, Phase::Checking | Phase::Proxy | Phase::Auto) && now >= self.next_probe
        {
            self.next_probe = now + PROBE_INTERVAL;
            // Probing is independent of the handoff watchdog and the controller thread.
            let (send, rx) = mpsc::sync_channel(1);
            self.probe = Some(rx);
            let options = self.id.strip_prefix("steam:").and_then(|id| id.parse().ok()).filter(|_| self.asks_options);
            std::thread::spawn(move || {
                let page = options.and_then(|appid| crate::steam_update_client::options::read(target, appid));
                let _ = send.send(page.map_or_else(|| worker().read(target), Ok));
            });
        }
        Mode::Covered(target.hwnd as HWND)
    }

    pub fn release(&mut self) {
        if self.awaiting_response() {
            self.target = None;
            self.blocked = false;
            self.probe = None;
            let mut active = ACTIVE.lock().unwrap();
            if active
                .as_ref()
                .is_some_and(|state| state.notice.launch == self.launch)
            {
                FRAMED.store(0, Ordering::Release);
                *active = None;
                publish(
                    &self.app,
                    &Notice {
                        id: self.id.clone(),
                        launch: self.launch,
                        phase: Phase::Closed,
                        prompt: None,
                        responding: false,
                    },
                );
            }
            if let Some(worker) = WORKER.get() {
                let launch = self.launch;
                std::thread::spawn(move || {
                    let _ = worker.clear(launch);
                });
            }
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        self.release();
    }
}

fn respond(launch: u64, version: u64, id: u32) -> Result<(), Failure> {
    if crate::steam_update_client::options::owns(version) { crate::steam_update_client::options::respond(launch, version, id) }
    else { worker().respond(launch, version, id) }
}

fn worker() -> &'static Worker {
    WORKER.get_or_init(Worker::new)
}

fn normalized(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn launch_title(title: &str, game: &str) -> bool {
    !game.is_empty()
        && [
            "launch ",
            "play ",
            "avvia ",
            "gioca ",
            "lancer ",
            "jouer ",
            "starten ",
            "spielen ",
            "iniciar ",
            "jugar ",
            "запустить ",
            "играть ",
            "launch options - ",
        ]
        .iter()
        .any(|prefix| title.strip_prefix(prefix) == Some(game))
}

/// «Launching» in every language of Steam (GameAction_LaunchingDialog_Title of its interface strings).
const LAUNCHING: &[&str] = &[
    "wird gestartet", "실행 중", "正在啟動", "iniciando", "spouštění", "جارٍ التشغيل", "indítás", "avvio in corso",
    "starter", "başlatılıyor", "käynnistetään", "meluncurkan", "wordt gestart", "запуск", "пускане", "startar",
    "a iniciar", "đang khởi động", "กำลังเปิด", "起動中", "γίνεται εκκίνηση", "启动中", "launching", "se lansează",
    "lancement", "uruchamianie",
];
/// The button of that card, in every language of Steam (GameAction_LaunchingDialog_OpenSteam).
const OPEN_STEAM: &[&str] = &[
    "open steam", "steam öffnen", "steam 열기", "開啟 steam", "abrir en steam", "otevřít klienta", "افتح steam",
    "steam megnyitása", "apri steam", "buka steam", "åbn steam", "steam'i aç", "avaa steam", "steam openen",
    "відкрити steam", "отваряне на steam", "åpne steam", "öppna steam", "abrir o steam", "mở steam",
    "abrir steam", "เปิด steam", "steamを開く", "открыть steam", "άνοιγμα steam", "deschide steam",
    "ouvrir steam", "otwórz steam",
];

/// The caption of the card Steam shows while a game starts («Launching…»), already normalized.
fn launching_caption(title: &str) -> bool {
    ["launching", "avvio in corso", "lancement", "wird gestartet", "iniciando", "запуск"].iter().any(|start| title.starts_with(start))
        || LAUNCHING.contains(&title.trim_end_matches(['.', '…', ' ']))
}

/// That card as read: its only offer is to open Steam, and there is nothing to choose in it.
fn launching(prompt: &Snapshot) -> bool {
    use crate::steam_dialog_uia::Kind;
    launching_caption(&normalized(&prompt.title)) || prompt.controls.iter().all(|item| item.kind == Kind::Button)
        && prompt.controls.iter().any(|item| OPEN_STEAM.contains(&normalized(&item.name).as_str()))
}

fn names_game(text: &str, game: &str) -> bool {
    text.match_indices(game).any(|(at, name)| {
        let starts_here = text[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let ends_here = text[at + name.len()..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
        starts_here && ends_here
    })
}

fn recognized(prompt: &Snapshot, game: &str) -> bool {
    let game = normalized(game);
    let title = normalized(&prompt.title);
    if game.is_empty() || prompt.controls.iter().filter(|item| item.enabled).count() < 2 {
        return false;
    }
    // A generic "Launch <game>" caption can also host an agreement.
    // Only expose a real launch-option selector, never a pair of consent buttons.
    // Steam also heads that selector with the game's name alone. Two ways to start it or more, each a round
    // choice, and the game named in the heading: that is the selector, whatever the words around it.
    let ways = prompt.controls.iter().filter(|item| item.kind == crate::steam_dialog_uia::Kind::Radio && item.enabled).count();
    let options = ways >= 1 && launch_title(&title, &game) || ways >= 2 && names_game(&title, &game);
    // A cloud conflict is taken into Aster's frame only when its two saves can be told apart: the
    // frame copies the save about to be overwritten before it answers Steam. With labels Aster
    // does not understand there would be no copy, so Steam's own window goes to the player.
    options
        || cloud_title(&title)
            && save_choices(prompt).is_some()
            && prompt
                .text
                .iter()
                .any(|line| names_game(&normalized(line), &game))
}

/// The current client's «Cloud Conflict» window in every language of Steam (CloudConflict_AppLaunch_Header).
const CLOUD_CONFLICT: &[&str] = &[
    "cloud-konflikt", "클라우드 동기화 충돌", "雲端衝突", "conflicto con cloud", "konflikt s cloudem", "تعارض سحابي",
    "felhőütközés", "conflitto con il cloud", "konflik awan", "bulut çakışması", "cloud-ristiriita",
    "konflik cloud", "conflict met cloud", "конфлікт зі steam cloud", "конфликт със steam облака",
    "skykonflikt", "conflito com a cloud", "xung đột trên cloud", "conflicto con la nube",
    "ความขัดแย้งกับคลาวด์", "クラウドの競合", "конфликт со steam cloud", "διένεξη cloud", "云冲突",
    "conflito com a nuvem", "cloud conflict", "conflict de sincronizare cu cloudul", "conflit avec le cloud",
    "konflikt z chmurą",
];

/// The title of Steam's cloud conflict window, old and current, already normalized.
fn cloud_title(title: &str) -> bool {
    [
        "steam cloud",
        "steam - cloud sync conflict",
        "cloud sync conflict",
        "conflitto di sincronizzazione con il cloud",
        "conflit de synchronisation avec le cloud",
        "cloud-synchronisierungskonflikt",
        "conflicto de sincronización con la nube",
        "конфликт синхронизации с облаком",
    ]
    .contains(&title) || CLOUD_CONFLICT.contains(&title)
}

/// How Steam starts the labels of the two saves in its conflict window (CloudConflict_KeepLocal and
/// _KeepRemote of its interface strings). The frame in the interface reads the same words.
const LOCAL_SAVE: &[&str] = &[
    "local save", "lokaler speicherstand", "로컬 저장 데이터", "本機存檔", "almacenamiento local", "místní data",
    "ملف الحفظ المحلي", "helyi mentés", "salvataggio locale", "simpanan setempat", "gem data lokalt",
    "yerel kayıt", "paikallinen tallennus", "penyimpanan lokal", "lokale opslag", "локальні збереження",
    "локално съхранение", "lokal lagring", "spara lokalt", "dados locais", "bản lưu trên máy",
    "บันทึกภายในเครื่อง", "ローカルセーブ", "локальные сохранения", "τοπική αποθήκευση", "本地存档", "salvarea locală",
    "sauvegarde locale", "zapis lokalny",
];
const CLOUD_SAVE: &[&str] = &[
    "cloud save", "cloudspeicherstand", "클라우드 저장 데이터", "雲端存檔", "almacenamiento en cloud", "cloudová data",
    "ملف حفظ السحابة", "felhőmentés", "salvataggio su steam cloud", "simpanan awan", "gem data i skyen",
    "bulut kaydı", "cloud-tallennus", "penyimpanan cloud", "cloudopslag", "збереження у steam cloud",
    "съхранение в облака", "skylagring", "spara i cloud", "dados na cloud", "bản lưu trên cloud",
    "almacenamiento en la nube", "บันทึกบนคลาวด์", "クラウドセーブ", "облачные сохранения", "αποθήκευση cloud", "云存档",
    "dados na nuvem", "salvarea din cloud", "sauvegarde sur le cloud", "zapis w chmurze",
];

/// The «this PC» and «cloud» buttons of a conflict, only when each is there exactly once.
fn save_choices(prompt: &Snapshot) -> Option<(u32, u32)> {
    use crate::steam_dialog_uia::Kind;
    let pick = |labels: &[&str]| {
        let mut found = prompt.controls.iter().filter(|control| control.enabled && control.kind == Kind::Button
            && labels.iter().any(|label| normalized(&control.name).starts_with(label)));
        let first = found.next()?;
        found.next().is_none().then_some(first.id)
    };
    let (local, cloud) = (pick(LOCAL_SAVE)?, pick(CLOUD_SAVE)?);
    (local != cloud).then_some((local, cloud))
}

fn caption(hwnd: HWND) -> String {
    let mut title = [0u16; 256];
    let len = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32) };
    String::from_utf16_lossy(&title[..len.max(0) as usize])
}

// A recognizably titled launch dialog can appear behind the curtain without
// taking focus. Generic Steam windows remain eligible only when they ask up front.
pub(crate) fn find_background_launch_prompt(game: &str, launch: u64) -> Option<HWND> {
    struct Search {
        game: String,
        launch: u64,
        count: usize,
        answer: Option<HWND>,
        ambiguous: bool,
    }
    unsafe extern "system" fn visit(hwnd: HWND, state: LPARAM) -> i32 {
        let state = unsafe { &mut *(state as *mut Search) };
        state.count += 1;
        if state.count > 256 {
            state.ambiguous = true;
            return 0;
        }
        if unsafe { IsWindowVisible(hwnd) } != 0
            && launch_title(&normalized(&caption(hwnd)), &state.game)
            && steam_target(hwnd, state.launch).is_some_and(|target| target.hwnd == hwnd as isize)
        {
            if state.answer.replace(hwnd).is_some() {
                state.ambiguous = true;
                return 0;
            }
        }
        1
    }
    let mut search = Search {
        game: normalized(game),
        launch,
        count: 0,
        answer: None,
        ambiguous: false,
    };
    unsafe {
        EnumWindows(Some(visit), &mut search as *mut Search as LPARAM);
    }
    if search.ambiguous {
        None
    } else {
        search.answer
    }
}

/// The highest visible, titled Steam window, for a notice Steam waits on whose title Aster can't
/// predict. Its open popup is taken by `steam_target`.
pub(crate) fn front_steam_window() -> Option<HWND> {
    let (asking, any) = steam_windows();
    asking.or(any)
}

/// The highest Steam window that can be asking something: not the Library, the friends list or the card
/// that only says a game is starting. For a question Steam's log reports while no window of it is in front.
pub(crate) fn asking_steam_window() -> Option<HWND> {
    steam_windows().0
}

/// The window of a question Steam's own log reports: the one in front, else the one that can be asking, else
/// Steam's highest window, so the question is never left behind the launch scene with nothing to press
/// (Batman: Arkham City, 24 Dec: the window that asked how to start was titled like the Library).
pub(crate) fn question_window(front: Option<HWND>) -> Option<HWND> {
    front.or_else(asking_steam_window).or_else(front_steam_window)
}

/// The highest visible, titled Steam window that isn't one of its standing ones, and the highest of all.
fn steam_windows() -> (Option<HWND>, Option<HWND>) {
    struct Found { seen: usize, asking: Option<HWND>, any: Option<HWND> }
    unsafe extern "system" fn visit(hwnd: HWND, found: LPARAM) -> i32 {
        let found = unsafe { &mut *(found as *mut Found) };
        found.seen += 1;
        if found.seen > 256 { return 0; }
        if unsafe { IsWindowVisible(hwnd) } == 0 || caption(hwnd).is_empty() { return 1; }
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if crate::launcher::exe_of(pid).is_some_and(|exe| installed_steam_executable(&exe)) {
            found.any.get_or_insert(hwnd);
            if !crate::launch_curtain::passive_steam_window(hwnd) {
                found.asking = Some(hwnd);
                return 0;
            }
        }
        1
    }
    let mut found = Found { seen: 0, asking: None, any: None };
    unsafe { EnumWindows(Some(visit), &mut found as *mut Found as LPARAM); }
    (found.asking, found.any)
}

fn steam_target(hwnd: HWND, launch: u64) -> Option<Target> {
    if hwnd.is_null() || !crate::app_controller::input_desktop_matches() {
        return None;
    }
    let popup = unsafe { GetLastActivePopup(hwnd) };
    let hwnd = if !popup.is_null() && popup != hwnd && unsafe { IsWindowVisible(popup) } != 0 {
        popup
    } else {
        hwnd
    };
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    let exe = crate::launcher::exe_of(pid)?;
    if !installed_steam_executable(&exe) {
        return None;
    }
    if caption(hwnd).is_empty() && unsafe { IsWindowEnabled(hwnd) } == 0 {
        return None;
    }
    Some(Target {
        hwnd: hwnd as isize,
        pid,
        launch,
    })
}

pub(crate) fn installed_steam_executable(executable: &str) -> bool {
    use crate::library::reg;
    use std::path::Path;
    let registered = reg::hkcu_str(r"Software\Valve\Steam", "SteamPath")
        .or_else(|| reg::hklm_str(r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath"))
        .unwrap_or_else(|| r"C:\Program Files (x86)\Steam".to_owned());
    let root = crate::launcher::normalize_dir(&registered);
    let actual = crate::launcher::normalize_path(executable);
    actual.starts_with(&root) && {
        let relative = &actual[root.len()..];
        relative == "steam.exe"
            || (relative.starts_with(r"bin\cef\")
                && Path::new(relative)
                    .file_name()
                    .and_then(|name| name.to_str())
                    == Some("steamwebhelper.exe"))
    }
}

/// Hand the question to Steam's own window: in front of the launch scene, focused, controller on.
fn native(state: &mut Active, id: &str, why: &str) {
    if state.notice.phase != Phase::Native {
        failure::log("INFO", Code::SteamPromptUnanswered, &format!("launch {id}: Steam window shown in front for the player ({why})"));
    }
    state.notice.phase = Phase::Native;
    state.notice.prompt = None;
    state.notice.responding = false;
    state.answer_by = None;
}

/// Labels of a button that only goes on with the launch.
const GO_ON: [&str; 21] = [
    "play", "play game", "launch", "launch game", "continue",
    "gioca", "avvia", "avvia gioco", "continua",
    "jouer", "lancer", "continuer",
    "spielen", "starten", "weiter",
    "jugar", "iniciar", "continuar",
    "играть", "запустить", "продолжить",
];
/// Labels of a button that only puts a notice away («ок» is the Cyrillic one).
const CLOSE_ONLY: [&str; 8] = ["ok", "ок", "close", "chiudi", "fermer", "schließen", "cerrar", "закрыть"];
/// Labels of the button that backs out of a notice, which may sit next to the one that goes on.
const BACK_OUT: [&str; 6] = ["cancel", "annulla", "annuler", "abbrechen", "cancelar", "отмена"];
/// Words of a question that must stay the player's whatever its buttons say: terms, saves, payments,
/// installs and removals, restarts, a session open elsewhere, settings. Word stems, in the six
/// languages read here.
const PLAYER_ONLY: &[&str] = &[
    // Terms and licences.
    "accept", "agree", "eula", "licen", "terms", "privacy", "accett", "termini", "accepter", "conditions",
    "akzept", "zustimm", "bedingungen", "lizenz", "acept", "condiciones", "приня", "соглас", "лиценз", "услови",
    // Saves and the cloud.
    "cloud", "conflict", "sync", "upload", "conflitto", "sincron", "nuvola", "nuage", "konflikt", "conflicto",
    "nube", "облак", "конфликт", "синхрон",
    // Money.
    "buy", "purchase", "pay", "price", "acquist", "compra", "paga", "prezzo", "achat", "achet", "paie", "prix",
    "kauf", "zahl", "preis", "precio", "купи", "покуп", "оплат", "цена",
    // Installing, removing, deleting («instal» also reads uninstall, disinstalla, désinstaller…).
    "instal", "delete", "remove", "erase", "elimin", "rimuov", "cancella", "supprim", "effac", "lösch",
    "entfern", "borrar", "quitar", "установ", "удал", "стер",
    // Restarts and a session open somewhere else.
    "restart", "reboot", "session", "riavvi", "redémarr", "neustart", "neu start", "reinici", "sesión",
    "sitzung", "перезапус", "перезагруз", "сеанс", "сесси",
    // Settings and updates.
    "setting", "update",
];

/// How much of a closed notice is repeated to the player.
const MAX_SAID: usize = 600;

fn label(name: &str) -> String {
    // «&OK», «Play (P)», «Continue…» read as the plain word.
    let name = name.replace('&', "");
    let name = name.split(" (").next().unwrap_or(&name);
    normalized(name.trim_end_matches(['.', '…', ' ']))
}

/// What Aster may do by itself with a Steam notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer<'a> {
    /// Press the one button that goes on with the launch.
    GoOn(&'a crate::steam_dialog_uia::Control),
    /// Press the one button of a box that can only be closed; what it said is repeated to the player.
    Close(&'a crate::steam_dialog_uia::Control),
}

impl<'a> Answer<'a> {
    fn control(self) -> &'a crate::steam_dialog_uia::Control {
        match self { Answer::GoOn(control) | Answer::Close(control) => control }
    }
}

/// The one button Aster may press for the player. This is a list of what is allowed, and anything
/// that is not on it stays the player's (None): Steam's window then goes in front, on the black
/// layer, driven with the pad.
///
/// Allowed, and only all together:
/// - Steam's log says this game's launch is at its notices (`at_notices`);
/// - the notice is about this game: its title is the game's, a «Play <game>» one or plain «Steam»,
///   or its text names the game;
/// - it holds push buttons only (no check box, no radio button, not even a disabled one), and every
///   one of them carries a known label;
/// - either exactly one button goes on and the others only back out, or the box has one single
///   button that closes it;
/// - none of the PLAYER_ONLY words is anywhere in it.
fn automatic<'a>(prompt: &'a Snapshot, game: &str, at_notices: bool) -> Option<Answer<'a>> {
    use crate::steam_dialog_uia::Kind;
    if !at_notices || prompt.controls.is_empty() { return None; }
    if prompt.controls.iter().any(|control| control.kind != Kind::Button) { return None; }
    let (title, game) = (normalized(&prompt.title), normalized(game));
    if game.is_empty() || cloud_title(&title) { return None; }
    let text: Vec<String> = prompt.text.iter().map(|line| normalized(line)).collect();
    let about_game = title == "steam" || title == game || launch_title(&title, &game)
        || names_game(&title, &game) || text.iter().any(|line| names_game(line, &game));
    if !about_game { return None; }
    // The game's own name is not part of the question: «Need for Speed Payback» may still be played.
    let words = std::iter::once(&title).chain(text.iter())
        .map(|line| line.replace(game.as_str(), " "))
        .chain(prompt.controls.iter().map(|control| normalized(&control.name)))
        .collect::<Vec<_>>().join(" ");
    if PLAYER_ONLY.iter().any(|word| words.contains(word)) { return None; }
    let labels: Vec<String> = prompt.controls.iter().map(|control| label(&control.name)).collect();
    let is = |list: &[&str], label: &str| list.contains(&label);
    if !labels.iter().all(|label| is(&GO_ON, label) || is(&CLOSE_ONLY, label) || is(&BACK_OUT, label)) { return None; }
    let go_on: Vec<_> = prompt.controls.iter().zip(&labels).filter(|(_, label)| is(&GO_ON, label)).map(|(control, _)| control).collect();
    match go_on[..] {
        // «Play» next to «Cancel» or «Close». An «OK» beside it would be a second way on.
        [control] => {
            let others_back_out = labels.iter().filter(|label| !is(&GO_ON, label))
                .all(|label| !matches!(label.as_str(), "ok" | "ок"));
            (control.enabled && others_back_out).then_some(Answer::GoOn(control))
        }
        // A box with one button that only closes it, and nothing else in it.
        [] => match &prompt.controls[..] {
            [only] if only.enabled && is(&CLOSE_ONLY, &labels[0]) => Some(Answer::Close(only)),
            _ => None,
        },
        _ => None,
    }
}

/// A notice's title and text on one line, cut to `limit` characters.
fn said(prompt: &Snapshot, limit: usize) -> String {
    let text = std::iter::once(prompt.title.as_str()).chain(prompt.text.iter().map(String::as_str))
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty()).collect::<Vec<_>>().join(" — ");
    text.chars().take(limit).collect()
}

/// The event the interface already shows as «Aster pressed OK on a message from <game>» (the same
/// one a GOG game's box with only OK sends, gog_dialog.rs).
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Closed<'a> { game_id: &'a str, name: &'a str, text: &'a str }

fn publish(app: &AppHandle, notice: &Notice) {
    let _ = app.emit_to("main", "game-launch-dialog", notice);
}

pub(crate) fn allows_action(target: Target) -> bool {
    crate::launch_curtain::accepts_steam_prompt(target.launch)
        && ACTIVE.lock().unwrap().as_ref().is_some_and(|state| {
            state.target == Some(target)
                && matches!(state.notice.phase, Phase::Proxy | Phase::Auto)
                && state.notice.responding
        })
}

#[tauri::command]
pub(crate) fn steam_launch_prompt(webview: Webview, id: String) -> Option<Notice> {
    (webview.label() == "main")
        .then(|| {
            ACTIVE
                .lock()
                .unwrap()
                .as_ref()
                .filter(|state| {
                    state.notice.id == id
                        && crate::launch_curtain::accepts_steam_prompt(state.notice.launch)
                })
                .map(|state| state.notice.clone())
        })
        .flatten()
}

/// The interface has no saved answer for the question it was given: Steam's own window asks the player.
#[tauri::command]
pub(crate) fn steam_launch_show(webview: Webview, launch: u64) {
    if webview.label() != "main" { return; }
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(state) = active.as_mut().filter(|state| state.notice.launch == launch && state.notice.phase == Phase::Proxy) {
        let id = state.notice.id.clone();
        native(state, &id, "no saved answer");
        publish(webview.app_handle(), &state.notice);
    }
}

#[tauri::command]
pub(crate) async fn steam_launch_respond(
    webview: Webview,
    launch: u64,
    version: u64,
    control_id: u32,
) -> Result<(), &'static str> {
    if webview.label() != "main" || !crate::launch_curtain::accepts_steam_prompt(launch) {
        return Err("This Steam question has changed.");
    }
    {
        let mut active = ACTIVE.lock().unwrap();
        let state = active
            .as_mut()
            .filter(|state| {
                state.notice.launch == launch
                    && state.notice.phase == Phase::Proxy
                    && !state.notice.responding
                    && state.notice.prompt.as_ref().is_some_and(|prompt| {
                        prompt.version == version
                            && prompt
                                .controls
                                .iter()
                                .any(|item| item.id == control_id && item.enabled)
                    })
            })
            .ok_or("This Steam question has changed.")?;
        if !state.target.is_some_and(Target::is_live) {
            return Err("This Steam question has changed.");
        }
        state.notice.responding = true;
        state.answer_by = Some(Instant::now() + ANSWER_CONFIRMATION);
        publish(webview.app_handle(), &state.notice);
    }
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        if !crate::launch_curtain::accepts_steam_prompt(launch) {
            return Err(Failure::Stale);
        }
        respond(launch, version, control_id)
    })
    .await
    .unwrap_or(Err(Failure::ProviderUnavailable));
    // An answer whose outcome is unknown may have closed the window: the confirmation wait decides.
    if outcome.is_err() && outcome != Err(Failure::StatusUnknown) {
        let mut active = ACTIVE.lock().unwrap();
        if let Some(state) = active
            .as_mut()
            .filter(|state| state.notice.launch == launch && state.notice.responding)
        {
            let id = state.notice.id.clone();
            if outcome == Err(Failure::Stale) && state.refused == 0 && state.target.is_some_and(Target::is_live) {
                // The window changed under the answer: it is read again and asked again in Aster's dialog.
                state.refused = 1;
                state.notice.phase = Phase::Checking;
                state.notice.prompt = None;
                state.notice.responding = false;
                state.answer_by = None;
                crate::log::info(&format!("launch {id}: Steam's question is read and asked again, the answer was not taken"));
            } else {
                native(state, &id, "answer not confirmed");
            }
            publish(webview.app_handle(), &state.notice);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::steam_dialog_uia::{Control, Kind};

    fn prompt(title: &str, body: &str, labels: &[&str]) -> Snapshot {
        Snapshot {
            launch: 7,
            version: 1,
            title: title.into(),
            text: vec![body.into()],
            controls: labels.iter().enumerate().map(|(index, name)| Control {
                id: index as u32 + 1,
                name: (*name).into(),
                kind: Kind::Button,
                selected: None,
                enabled: true,
            }).collect(),
        }
    }

    #[test]
    fn the_pad_drives_only_the_steam_window_handed_to_the_player() {
        assert!(player_drives(12, 12, Phase::Native));
        // While Aster reads the window, answers it, or shows its own frame over it.
        for phase in [Phase::Checking, Phase::Proxy, Phase::Auto, Phase::Fallback, Phase::License, Phase::Closed] {
            assert!(!player_drives(12, 12, phase), "{phase:?}");
        }
        // Another Steam window, or none.
        assert!(!player_drives(13, 12, Phase::Native));
        assert!(!player_drives(0, 0, Phase::Native));
    }

    #[test]
    fn steam_cloud_must_identify_the_game_and_offer_a_choice() {
        let mut cloud = prompt("Steam Cloud", "Conflicting saves for Portal 2", &["Cloud Save", "Local Save"]);
        assert!(recognized(&cloud, "Portal 2"));
        assert!(!recognized(&cloud, "Portal 20"));
        assert!(!recognized(&cloud, "Balatro"));
        cloud.controls[1].enabled = false;
        assert!(!recognized(&cloud, "Portal 2"));
        let current = prompt("Conflitto con il Cloud", "I salvataggi locali di Portal 2 sono in conflitto con quelli memorizzati su Steam Cloud.",
            &["Salvataggio locale\nData di modifica: 20/12/2026 Più recenti", "Salvataggio su Steam Cloud", "Annulla"]);
        assert!(recognized(&current, "Portal 2"));
        assert_eq!(save_choices(&current), Some((1, 2)));
        assert!(automatic(&current, "Portal 2", true).is_none());
    }

    #[test]
    fn a_cloud_conflict_aster_cannot_read_stays_in_steams_window() {
        // The title is the conflict's, the game is named, but the two saves can't be told apart:
        // Aster's frame would answer Steam with no copy of the save about to be lost.
        for buttons in [
            &["Cloud", "Local"][..],
            &["Keep this one", "Keep the other one"][..],
            &["Local Save", "Local Save (older)"][..],
            &["Cloud Save", "Cancel"][..],
        ] {
            let conflict = prompt("Cloud Conflict", "Portal 2 has saves that conflict with Steam Cloud.", buttons);
            assert!(!recognized(&conflict, "Portal 2"), "{buttons:?}");
            assert!(save_choices(&conflict).is_none(), "{buttons:?}");
            // Nor is it ever answered by Aster, whatever Steam's log says.
            assert!(automatic(&conflict, "Portal 2", true).is_none(), "{buttons:?}");
        }
    }

    const GAME: &str = "Need for Speed Heat";

    #[test]
    fn a_plain_notice_is_answered_only_while_steam_shows_its_notices() {
        let notice = prompt(GAME, "This game uses a third-party account: EA account", &["Play", "Cancel"]);
        assert!(matches!(automatic(&notice, GAME, true), Some(Answer::GoOn(control)) if control.name == "Play"));
        // The same window at any other moment of the launch is the player's.
        assert_eq!(automatic(&notice, GAME, false), None);
        // In the other languages read here, with Steam's «Play <game>» caption.
        for (title, go, back) in [("Gioca Need for Speed Heat", "Gioca", "Annulla"), ("Jouer Need for Speed Heat", "Jouer", "Annuler"),
            ("Spielen Need for Speed Heat", "Spielen", "Abbrechen"), ("Jugar Need for Speed Heat", "Jugar", "Cancelar"),
            ("Играть Need for Speed Heat", "Играть", "Отмена")] {
            let notice = prompt(title, "EA", &[go, back]);
            assert!(matches!(automatic(&notice, GAME, true), Some(Answer::GoOn(control)) if control.name == go), "{title}");
        }
        // A game whose own name holds a guarded word can still be played.
        let payback = prompt("Need for Speed Payback", "Need for Speed Payback uses an EA account", &["&Play", "Close"]);
        assert!(matches!(automatic(&payback, "Need for Speed Payback", true), Some(Answer::GoOn(_))));
    }

    #[test]
    fn a_notice_that_is_not_on_the_list_goes_to_the_player() {
        for (title, body, buttons) in [
            // Not about this game.
            ("Portal 2", "This game uses a third-party account", &["Play", "Cancel"][..]),
            ("Friends List", "", &["OK"][..]),
            // A button Aster does not know, even next to «Play».
            (GAME, "Ready", &["Play", "Play in VR"][..]),
            (GAME, "Ready", &["Play", "Options", "Cancel"][..]),
            (GAME, "Ready", &["Yes", "No"][..]),
            (GAME, "Ready", &["Cancel"][..]),
            // Two ways on.
            (GAME, "Ready", &["Play", "Continue"][..]),
            (GAME, "Ready", &["Play", "OK"][..]),
            ("Steam", "Choose", &["OK", "Cancel"][..]),
            // Terms, saves, money, installs, removals, restarts, another session: never, in any language.
            ("Launch Need for Speed Heat", "End User License Agreement", &["Continue", "Cancel"][..]),
            ("Steam", "Cloud sync conflict", &["Continue", "Cancel"][..]),
            ("Steam Cloud", "Your saves are out of date", &["Play", "Cancel"][..]),
            (GAME, "Purchase the full game to continue", &["Continue", "Cancel"][..]),
            (GAME, "Acquista il gioco completo", &["Continua", "Annulla"][..]),
            (GAME, "Acheter le jeu complet", &["Continuer", "Annuler"][..]),
            (GAME, "Vollversion kaufen", &["Weiter", "Abbrechen"][..]),
            (GAME, "Comprar el juego completo", &["Continuar", "Cancelar"][..]),
            (GAME, "Купить полную версию", &["Продолжить", "Отмена"][..]),
            (GAME, "Uninstall the old version", &["Continue", "Cancel"][..]),
            (GAME, "Disinstallare la versione precedente", &["Continua", "Annulla"][..]),
            (GAME, "Désinstaller l'ancienne version", &["Continuer", "Annuler"][..]),
            (GAME, "Alte Version deinstallieren", &["Weiter", "Abbrechen"][..]),
            (GAME, "Desinstalar la versión anterior", &["Continuar", "Cancelar"][..]),
            (GAME, "Удалить старую версию", &["Продолжить", "Отмена"][..]),
            (GAME, "I salvataggi saranno eliminati", &["Continua", "Annulla"][..]),
            (GAME, "Die Spielstände werden gelöscht", &["OK"][..]),
            ("Install Microsoft Visual C++", "Need for Speed Heat setup", &["Play", "Cancel"][..]),
            (GAME, "Steam must restart", &["OK"][..]),
            (GAME, "Riavvia Steam per continuare", &["OK"][..]),
            (GAME, "Another session is running on a different computer", &["Continue", "Cancel"][..]),
            (GAME, "Un'altra sessione è in corso su un altro computer", &["Continua", "Annulla"][..]),
        ] {
            assert_eq!(automatic(&prompt(title, body, buttons), GAME, true), None, "{title}: {body}");
        }
    }

    #[test]
    fn a_box_to_tick_or_a_choice_is_never_decided_by_aster() {
        let plain = prompt(GAME, "Ready", &["Play", "Cancel", "Don't show this again"]);
        for (kind, enabled) in [(Kind::Checkbox, true), (Kind::Checkbox, false), (Kind::Radio, true), (Kind::Radio, false)] {
            let mut notice = plain.clone();
            notice.controls[2].kind = kind;
            notice.controls[2].selected = Some(false);
            notice.controls[2].enabled = enabled;
            assert_eq!(automatic(&notice, GAME, true), None, "{kind:?} enabled {enabled}");
        }
        let mut waiting = prompt(GAME, "Ready", &["Play", "Cancel"]);
        waiting.controls[0].enabled = false;
        assert_eq!(automatic(&waiting, GAME, true), None, "the button is not ready to be pressed");
    }

    #[test]
    fn a_box_with_only_ok_is_closed_only_among_the_notices_and_then_repeated() {
        let error = prompt("Steam", "Need for Speed Heat is not available on your current platform.", &["&OK"]);
        // After the notices (the game failed to start): Steam's window stays for the player to read.
        assert_eq!(automatic(&error, GAME, false), None);
        // Among the notices it is closed, and what it said is what Aster repeats.
        assert!(matches!(automatic(&error, GAME, true), Some(Answer::Close(control)) if control.name == "&OK"));
        assert_eq!(said(&error, 600), "Steam — Need for Speed Heat is not available on your current platform.");
        assert_eq!(said(&error, 9), "Steam — N");
        let cyrillic = prompt("Steam", "Need for Speed Heat", &["ОК"]);
        assert!(matches!(automatic(&cyrillic, GAME, true), Some(Answer::Close(_))));
        // A missing licence is the player's to read in Steam's own window.
        let licence = prompt("Steam", "No licenses for Need for Speed Heat", &["OK"]);
        assert_eq!(automatic(&licence, GAME, true), None);
    }

    #[test]
    fn steam_launch_caption_alone_never_exposes_acceptance_controls() {
        let terms = prompt("Launch Sonic Mania", "License", &["Accept", "Decline"]);
        assert!(!recognized(&terms, "Sonic Mania"));
        let mut options = prompt("Avvia Portal 2", "Opzioni di avvio", &["Standard", "Gioca", "Annulla"]);
        options.controls[0].kind = Kind::Radio;
        assert!(recognized(&options, "Portal 2"));
        assert!(!recognized(&options, "Portal"));
    }
}

