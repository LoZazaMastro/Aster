import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { Script } from "node:vm";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { transformWithOxc } from "vite";

// Execute the production TSX action handlers, without mounting a WebView or connecting to Steam.
const read = file => readFileSync(new URL(file, import.meta.url), "utf8");
const store = read("./store.ts");
const details = read("./views/Details.tsx");
const dialog = read("./components/StoreInstallDialog.tsx");
const family = read("./components/SteamFamily.tsx");
const util = read("./util.ts");
function between(source, first, last) {
  const start = source.indexOf(first);
  const end = source.indexOf(last, start + first.length);
  assert.ok(start >= 0 && end > start, "Missing source range " + first + " ... " + last);
  return source.slice(start, end);
}
const source = [
  between(util, "export const SOURCE_NAME", "const durationUnit"),
  between(util, "export function installLabel", "export function hash"),
  between(read("./storeInstall.ts"), "export const externalInstall", "export function launcherInstallStatus"),
  ...["isStoreItem", "isCatalog", "isGame"].map(name => store.split("\n").find(line => line.startsWith("export const " + name + " ="))),
  between(store, "export async function launchFromDetails", "export function isRunning"),
  between(store, "export async function startInstall(", "const storeUpdateQueue"),
  between(store, "export async function startSteamUpdates", "async function runNextStoreUpdate"),
  between(store, "function dropInstall(", "function pace("),
  between(store, "const uninstallAsked", "export function sourceLabel("),
  "function steamRows(games, steamUpdates, steamEnabled = true) {",
  between(read("./storeUpdates.ts"), "const steam = (steamEnabled", "const availableXbox"),
  "return steam; }",
  between(details, "const PLAY_ICON =", "export function Details("),
  "function buttons(game, install, running, armed, uninstalling, steamCancel = {}) {",
  // No game is moving here: a move replaces these actions with «Moving…» and its X.
  "const move = undefined;",
  between(details, "const actions: Action[] = game && move ?", "const byId = actionId"),
  "return actions; }",
  "function destinations(game, options, location, free, onInstall, onClose) {",
  "const settled = {current:false}, freeRequest = {current:0}, present = true, layer = {current:null};",
  "const xbox = false, language = null, volumes = undefined;",
  between(dialog, "const finish = ", "const close = "),
  between(dialog, "const needed =", "const title = "),
  "return rows; }",
  "function requestLibraries(game, close) {",
  "const live = true, settled = {current:false};",
  "return " + between(dialog, "api.storeInstallOptions(", "return () => { live = false;"),
  "}",
  family.slice(family.indexOf("type Activity =")),
  "({ buttons, destinations, requestLibraries, launchSelected, startInstall, installProgress, startSteamUpdates, steamRows, gameUninstalled, subscribe, refresh, SteamFamily });",
].join("\n").replace(/^export /gm, "");
const compiled = await transformWithOxc(source, "steamUserFlow.tsx", { jsx: { runtime: "classic" } });
const script = new Script(compiled.code);
const game = Object.freeze({ id: "steam:42", sourceId: "42", source: "steam", name: "Test", installed: true });
const available = Object.freeze({ ...game, installed: false });
const t = (text, args) => text.replace(/\{(\w+)\}/g, (_, key) => args[key]);
const noop = () => {};
const settle = () => new Promise(resolve => setImmediate(resolve));

function fixture() {
  const calls = [], notices = [];
  const installStarts = new Map();
  const state = { detailsId: game.id, installs: {}, uninstalling: [], running: [], games: [game], catalog: [],
    accounts: { steam: { connected: true, user: "Test" } } };
  const observers = new Set();
  const setSteam = steam => {
    const previous = { ...state };
    state.accounts = { steam };
    observers.forEach(callback => callback(state, previous));
  };
  const handlers = {};
  const api = new Proxy({}, {
    get: (_, method) => async (...args) => {
      calls.push([method, args[0]]);
      return handlers[method]?.(...args);
    },
  });
  const result = script.runInNewContext({
    React, t, api, isTauri: true, toast: message => notices.push(message), errorText: String,
    get: () => state, set: value => Object.assign(state, typeof value === "function" ? value(state) : value),
    gameById: id => state.games.find(g => g.id === id),
    useStore: { getState: () => state, subscribe: callback => {
      observers.add(callback);
      return () => observers.delete(callback);
    } },
    installStarts, rememberInstalls: noop, trackActivityTransfer: noop,
    installSnapshotReady: true, rememberNativeUpdate: noop, removeQueuedStoreUpdate: noop, finishStoreUpdate: noop, pace: noop,
    uninstalledGames: new Map(), libraryIdentity: item => item.id, gameNoticeMedia: noop, notify: noop, rescanFresh: noop,
    document: { hidden: false, addEventListener: noop, removeEventListener: noop },
    window: { setInterval: noop, clearInterval: noop }, queueMicrotask: noop,
    useSyncExternalStore: (_, snapshot) => snapshot(), steamFamilyActivity: () => api.steamFamilyActivity(),
    matchMedia: () => ({ matches: true }), sound: { launch: noop }, closeGameDetails: noop,
    resumeGameWindow: id => calls.push(["resumeGameWindow", id]),
    TRASH: null, DOWNLOAD: null, BAG_ICON: null, SettingsShortcutIcon: noop,
    faceLabel: key => key.toUpperCase(), setArmed: value => { state.armed = value; },
    installOrigin: noop, beginInstall: noop, offAccount: false, storeGame: {}, gameDlcs: [], setPickingDlc: noop,
    hasAchievements: false, failedEmulator: false, closing: false, playtime: [],
    activityOrigin: noop, locale: () => "en", size: String,
  });
  const actions = (title = game, install) => result.buttons(title, install, state.running, !!state.armed, state.uninstalling.includes(title.id));
  return { ...result, actions, state, handlers, calls, notices, setSteam, observers, installStarts };
}

test("only a new Steam installation replaces an abandoned start time", async () => {
  for (const phase of ["pending", "downloading", "paused", "restoring", "new"]) {
    const ui = fixture();
    ui.installStarts.set(game.id, 123);
    ui.installStarts.set("steam:7", 456);
    if (!["restoring", "new"].includes(phase)) ui.state.installs[game.id] = { id: game.id, state: phase };
    const choice = phase === "restoring" ? undefined : { location: "D:\\Library" };
    await ui.startInstall(available, true, undefined, choice);
    assert.equal(ui.installStarts.get("steam:7"), 456);
    if (phase === "new") assert.ok(ui.installStarts.get(game.id) > 123);
    else assert.equal(ui.installStarts.get(game.id), 123);
    assert.equal(ui.calls.length, ["pending", "downloading"].includes(phase) ? 0 : 1);
  }
});

test("Steam install stays on the game page, with only registered library choices", async () => {
  const ui = fixture();
  const install = ui.actions(available)[0];
  assert.equal(install.label, "Install");
  install.run();
  assert.equal(ui.state.installAsk.id, game.id);
  assert.equal(ui.calls.length, 0);
  const paths = ["C:\\Steam", "D:\\Library"];
  const options = { location: paths[0], steamLibraries: paths.map(location => ({ location })) };
  const rows = ui.destinations(available, options, paths[1], null, choice => {
    assert.equal(choice.location, paths[1]);
    return ui.startInstall(available, true, undefined, choice);
  }, noop);
  assert.deepEqual(Array.from(rows, r => r.label), ["Install location", "Install"]);
  assert.deepEqual(Array.from(rows[0].choice.options, item => item.id), paths);
  rows[1].run();
  rows[1].run();
  await settle();
  assert.deepEqual(ui.calls, [["installGame", game.id]]);
});

test("network failure shows a warning, clears only pending entries and never opens a store", async () => {
  const ui = fixture();
  const fail = async () => { throw "Offline"; };
  ui.handlers.storeInstallOptions = ui.handlers.installGame = ui.handlers.queueSteamUpdates = fail;
  let closed = 0;
  await ui.requestLibraries(available, () => closed++);
  assert.equal(closed, 1);
  ui.state.installs.other = { state: "downloading" };
  await ui.startInstall(available, true);
  assert.equal(ui.state.installs[game.id], undefined);
  await ui.startSteamUpdates([{ id: game.id, source: "steam", actionable: true }]);
  assert.equal(ui.state.installs[game.id], undefined);
  assert.equal(ui.state.installs.other.state, "downloading");
  assert.equal(ui.notices.length, 3);
  assert.ok(ui.notices.every(text => text.includes("Offline")));
  assert.deepEqual(ui.calls.map(([name]) => name), ["storeInstallOptions", "installGame", "queueSteamUpdates"]);
});

test("a confirmed fresh install exposes a separate cancel action alongside pause and resume", () => {
  const ui = fixture();
  const icons = new Set();
  for (const [state, label] of [["downloading", "Pause"], ["paused", "Resume"]]) {
    let asked = 0;
    const buttons = ui.buttons(available, { id: game.id, state, steamControls: true, percent: 26, total: 100 }, [], false, false,
      { ask: () => { asked++; } });
    const control = buttons.find(button => button.id === "steam");
    assert.equal(control.label, label);
    const icon = renderToStaticMarkup(control.icon);
    assert.match(icon, /<path d="[^"]+"/);
    icons.add(icon);
    const cancel = buttons.find(button => button.id === "cancel");
    assert.equal(cancel.label, "Cancel download");
    cancel.run();
    assert.equal(asked, 1);
    assert.deepEqual(ui.calls, []);
  }
  assert.equal(icons.size, 2, "Collapsed pause and resume controls must have distinct glyphs");
});

test("download, update and installation actions reflect actual Steam state and controls", async () => {
  const ui = fixture();
  for (const [phase, label, control] of [
    [{state:"pending"}, "Waiting for Steam…"],
    [{state:"pending", queuePosition:2, update:true}, "Update queued · Steam · #2"],
    [{state:"downloading"}, "Downloading… 30%"],
    [{state:"downloading", steamControls:true}, "Downloading… 30%", "Pause"],
    [{state:"paused", update:true, steamControls:true}, "Update paused", "Resume"],
    [{state:"paused"}, "Install paused"],
    [{state:"downloading", percent:100}, "Installing…"],
    [{state:"installing", update:true, steamControls:true}, "Applying update… 30%"],
    [{state:"done"}, "Installed"],
  ]) {
    const buttons = ui.actions(game, { id: game.id, percent:30, total:100, ...phase });
    assert.equal(buttons[0].label, label);
    assert.equal(buttons.find(b => b.id === "steam")?.label, control);
    assert.ok(!buttons.some(b => ["uninstall","client","cancel"].includes(b.id)));
    buttons[0].run();
    buttons.find(b => b.id === "steam")?.run();
    // Each phase represents a new confirmed client snapshot after the previous action.
    if (control) await settle();
  }
  assert.deepEqual(ui.calls, [["cancelInstall",game.id],["resumeSteamTransfer",game.id]]);
});

test("all family copies occupied still allows a single launch attempt without an extra warning", async () => {
  const ui = fixture();
  const shared = { ...game, steamFamilyCopies: 1, steamFamilyPoolSize: 1 };
  ui.state.games = [shared];
  const off = ui.subscribe(noop);
  ui.handlers.steamFamilyActivity = async () => ({ 42: ["Alex"] });
  await ui.refresh();
  assert.match(renderToStaticMarkup(ui.SteamFamily({ game: shared, details: true })), /Alex is playing/);
  await ui.launchSelected(shared, undefined, true);
  assert.deepEqual(ui.calls, [["steamFamilyActivity", undefined], ["launchGame", game.id]]);
  assert.deepEqual(ui.notices, []);
  off();
});

const borrowed = { ...available, steamFamilyCopies: 1 };
const pending = { id: game.id, state: "pending", percent: 0 };
const missing = { id: game.id, state: "error", error: "Steam game unavailable", errorCode: "steam.game_unavailable" };
async function queueLoan(title = borrowed) {
  const ui = fixture();
  ui.state.games = [title];
  await ui.startInstall(title, true, undefined, { location: "D:\\Library" });
  await ui.installProgress({ ...pending, queuePosition: 2 });
  await ui.installProgress({ ...pending, queuePosition: 1 });
  return ui;
}

test("a loan removed while queued is explained once, without cached game or family details", async () => {
  const revoked = "This game is no longer shared with your account";
  for (const [error, errorCode] of [[missing.error, missing.errorCode], [revoked, "steam.license_revoked"]]) {
    const ui = await queueLoan();
    ui.state.games = [];
    ui.setSteam({ connected: true, user: "Test" });
    await ui.installProgress(pending);
    await ui.installProgress({ ...missing, error, errorCode });
    await ui.installProgress({ ...missing, error, errorCode });
    assert.deepEqual(ui.notices, [revoked]);
    assert.equal(ui.state.installs[game.id], undefined);
    assert.deepEqual(ui.calls, [["installGame", game.id]]);
  }
});

test("missing, canceled, disconnected, updated or owned games never invent a returned loan", async () => {
  for (const change of ["owned","purchased","canceled","offline","update","switched","signed-out","other-account","active"]) {
    const ui = await queueLoan(change === "owned" ? available : borrowed);
    if (change === "purchased") {
      ui.state.games = [available];
      await ui.installProgress(pending);
    }
    ui.state.games = [];
    if (change === "switched") ui.setSteam({ connected: true, user: "Other" });
    if (change === "signed-out") ui.setSteam({ connected: false, user: null });
    if (change === "active") await ui.installProgress({ ...pending, state: "downloading" });
    const event = { ...missing };
    if (change === "canceled") event.state = "canceled";
    if (change === "offline") Object.assign(event, { error: "Offline", errorCode: undefined });
    if (change === "update") event.update = true;
    if (change === "other-account") Object.assign(event, { error: "Steam is signed in to a different account", errorCode: "steam.account_changed" });
    await ui.installProgress(event);
    assert.deepEqual(ui.notices, [], change);
    assert.equal(ui.state.installs[game.id], undefined);
  }
  const ui = await queueLoan();
  await ui.installProgress({ ...missing, error: "Offline", errorCode: undefined });
  assert.deepEqual(ui.notices, ["Couldn't install Test: Offline"]);
});

test("family badges count the entire pool and clear stale occupancy on connection loss", async () => {
  const ui = fixture();
  const owned = { ...game, steamFamilyPoolSize: 2 };
  const shared = { ...owned, steamFamilyCopies: 2 };
  const render = (title, details = false) => renderToStaticMarkup(ui.SteamFamily({ game:title, details }));
  const friends = React.createElement("span", null, "Friends");
  const activity = game => renderToStaticMarkup(ui.SteamFamily({ game, details: true, friends }));
  const unsubscribe = ui.subscribe(noop);
  assert.equal(activity(owned), "<span>Friends</span>");
  assert.equal(activity(shared), "<span>Friends</span>");
  ui.handlers.steamFamilyActivity = async () => ({ 42: ["Alex"], 123: ["Other"] });
  await ui.refresh();
  assert.equal(render(owned), "");
  assert.equal(activity(owned), "<span>Friends</span>");
  assert.match(render(shared), /class="cover-store"[^>]*aria-label="Alex is playing"/);
  assert.match(render(shared, true), /Alex is playing/);
  ui.handlers.steamFamilyActivity = async () => ({ 42: ["Alex", "Sam"] });
  await ui.refresh();
  assert.equal(activity(owned), render(shared, true));
  assert.match(activity(owned), /Alex is playing/);
  assert.match(render(owned), /<path d="M5 13a2 2 0 0 1 2 -2h10/);
  assert.match(render(shared), /<path d="M5 13a2 2 0 0 1 2 -2h10/);
  ui.handlers.steamFamilyActivity = async () => { throw "Offline"; };
  await ui.refresh();
  assert.equal(render(owned), "");
  assert.equal(activity(owned), "<span>Friends</span>");
  assert.match(render(shared), /Steam Families/);
  assert.equal(render(shared, true), "");
  unsubscribe();
});

test("mounted family covers discard cached and in-flight names across Steam account changes", async () => {
  const ui = fixture();
  const details = () => renderToStaticMarkup(ui.SteamFamily({ game, details: true }));
  const offCover = ui.subscribe(noop);
  const offDetails = ui.subscribe(() => {});
  assert.equal(ui.observers.size, 1);
  ui.handlers.steamFamilyActivity = async () => ({ 42: ["First"] });
  await ui.refresh();
  assert.match(details(), /First/);
  const old = Promise.withResolvers();
  ui.handlers.steamFamilyActivity = () => old.promise;
  const pending = ui.refresh();
  ui.setSteam({ connected: false, user: null });
  assert.equal(details(), "");
  ui.handlers.steamFamilyActivity = async () => ({ 42: ["Second"] });
  ui.setSteam({ connected: true, user: "Test" });
  old.resolve({ 42: ["Stale"] });
  await pending;
  await settle();
  assert.match(details(), /Second/);
  offDetails();
  ui.setSteam({ connected: false, user: null });
  await ui.refresh();
  assert.equal(details(), "");
  assert.equal(ui.calls.length, 3);
  offCover();
  assert.equal(ui.observers.size, 0);
});

test("revocation blocks launch without removing files, metadata or the manual uninstall option", async () => {
  const ui = fixture();
  const revoked = Object.freeze({ ...game, steamLicenseRevoked:true, installDir:"D:\\Library\\Test", playtime:121 });
  ui.state.games = [revoked];
  const actions = ui.actions(revoked);
  assert.equal(actions[0].label, "License unavailable");
  assert.ok(actions[0].busy);
  actions[0].run();
  assert.ok(actions.some(b => b.id === "uninstall"));
  await ui.launchSelected(revoked, undefined, true);
  assert.equal(ui.notices[0], "This game is no longer shared with your account");
  assert.deepEqual(ui.calls, []);
  assert.equal(ui.state.games[0], revoked);
});

test("a revoked license can return to an existing session without starting a new process", async () => {
  const ui = fixture();
  ui.state.running = [{ id:game.id, detected:true }];
  const buttons = ui.actions({ ...game, steamLicenseRevoked:true });
  assert.equal(buttons[0].label, "Resume");
  assert.ok(!buttons.some(b => b.id === "uninstall"));
  buttons[0].run();
  await settle();
  assert.deepEqual(ui.calls, [["resumeGameWindow",game.id]]);
});

test("revoked games leave the update list and stale Update all requests skip only those games", async () => {
  const ui = fixture();
  const art = { cover: [] };
  const borrowed = { ...game, art, steamFamilyCopies: 1 };
  const sentinel = { ...game, id: "steam:43", sourceId: "43", art };
  const records = [borrowed, sentinel].map(g => ({ appId: g.sourceId, title: g.name, actionable: true }));
  const stale = ui.steamRows([borrowed, sentinel], records);
  assert.deepEqual(Array.from(stale, row => row.id), [borrowed.id, sentinel.id]);
  const revoked = Object.freeze({ ...borrowed, steamLicenseRevoked: true, steamFamilyCopies: 0 });
  ui.state.games = [revoked, sentinel];
  assert.deepEqual(Array.from(ui.steamRows(ui.state.games, records), row => row.id), [sentinel.id]);
  ui.handlers.queueSteamUpdates = async ids => Array.from(ids);
  await ui.startSteamUpdates([stale[0]]);
  assert.deepEqual(ui.calls, []);
  await ui.startSteamUpdates(stale);
  assert.deepEqual(ui.calls.map(([op, ids]) => [op, Array.from(ids)]), [["queueSteamUpdates", [sentinel.id]]]);
  assert.equal(ui.state.installs[revoked.id], undefined);
  assert.equal(ui.state.installs[sentinel.id].state, "pending");
  ui.state.games = [borrowed, sentinel];
  await ui.startSteamUpdates(ui.steamRows(ui.state.games, records));
  assert.deepEqual(Array.from(ui.calls.at(-1)[1]), [borrowed.id]);
});

test("uninstalling a different title leaves a revoked family installation untouched", async () => {
  const ui = fixture();
  const revoked = Object.freeze({ ...game, steamLicenseRevoked: true, installDir: "D:\\Library\\Test" });
  const sentinel = { ...game, id: "steam:43", sourceId: "43" };
  ui.state.games = [revoked, sentinel];
  await ui.gameUninstalled(sentinel.id);
  assert.equal(ui.state.games.length, 1);
  assert.equal(ui.state.games[0], revoked);
  assert.equal(ui.state.detailsId, revoked.id);
  assert.equal(ui.actions(revoked)[0].label, "License unavailable");
  assert.deepEqual(ui.calls, []);
});

test("Uninstall takes a second press for this title and ignores a third press", async () => {
  const ui = fixture();
  const button = () => ui.actions().find(b => b.id === "uninstall");
  assert.equal(button().label, "Uninstall");
  button().run();
  assert.deepEqual(ui.calls, []);
  assert.equal(button().label, "Press A again");
  button().run();
  assert.equal(button().label, "Uninstalling…");
  button().run();
  await settle();
  // The line the log gets about the open page is not a request to the store.
  assert.deepEqual(ui.calls.filter(call => call[0] !== "log"), [["uninstallGame", game.id]]);
});

test("overlapping removals guard Play and updates by store ID", async () => {
  const ui = fixture();
  const other = { ...game, id: "epic:42", source: "epic", managedInstall: true };
  const next = { ...game, id: "steam:43", sourceId: "43" };
  ui.state.games = [game, other, next];
  let release;
  ui.handlers.uninstallGame = id => id === game.id
    ? new Promise(resolve => { release = resolve; }) : Promise.reject("Offline");
  ui.handlers.queueSteamUpdates = ids => ids;
  const remove = title => ui.actions(title).find(b => b.id === "uninstall").run();
  const stalePlay = ui.actions()[0];
  remove(game); remove(game);
  remove(other); remove(other);
  await settle();
  assert.ok(ui.actions()[0].busy);
  assert.ok(!ui.actions(other)[0].busy);
  stalePlay.run();
  await ui.startSteamUpdates([game, next].map(({ id, source }) => ({ id, source, actionable: true })));
  assert.equal(ui.calls.some(([name]) => name === "launchGame"), false);
  const batch = ui.calls.find(([name]) => name === "queueSteamUpdates");
  assert.deepEqual([...batch[1]], [next.id]);
  release();
  await settle();
  assert.ok(ui.state.games.includes(other));
  assert.ok(!ui.state.games.includes(game));
  assert.equal(ui.state.uninstalling.length, 0);
});

test("an unsuccessful uninstall leaves the local game and its actions intact", async () => {
  const ui = fixture();
  ui.handlers.uninstallGame = async () => { throw "Offline"; };
  for (let press = 0; press < 2; press++) ui.actions().find(b => b.id === "uninstall").run();
  await settle();
  assert.equal(ui.state.games[0], game);
  assert.equal(ui.state.uninstalling.length, 0);
  assert.equal(ui.actions()[0].label, "Play");
  assert.equal(ui.actions().find(b => b.id === "uninstall").label, "Uninstall");
  assert.match(ui.notices[0], /Offline/);
  assert.deepEqual(ui.calls, [["uninstallGame", game.id]]);
});

test("Steam purchase and launch failures never fall back to external navigation", async () => {
  const ui = fixture();
  // A Steam store game has no Buy button, not even one that only answers with a notice: the page carries a note.
  const shown = ui.actions({ ...available, tags:["store"] });
  assert.equal(shown.some(button => button.id === "store" || button.primary), false);
  assert.match(details, /isStoreItem\(game\) && game\.source === "steam" && <p className="details-note is-info">\{t\("Steam purchases are unavailable in Aster"\)\}<\/p>/);
  assert.deepEqual(ui.calls, []);
  assert.deepEqual(ui.notices, []);
  ui.handlers.launchGame = async () => { throw "Offline"; };
  assert.equal(ui.actions()[0].label, "Play");
  ui.actions()[0].run();
  await settle();
  assert.equal(ui.state.running.length, 0);
  assert.equal(ui.state.launching.phase, "error");
  assert.deepEqual(ui.calls, [["launchGame", game.id]]);
});

test("all Steam management commands stay on the internal bridge without URI fallbacks", () => {
  const api = read("./api.ts");
  for (const [method, command] of Object.entries({
    installGame:"install_game", storeInstallOptions:"store_install_options", startSteamUpdate:"start_steam_update",
    queueSteamUpdates:"queue_steam_updates", resumeSteamTransfer:"resume_steam_transfer",
    steamInstallCancelable:"steam_install_cancelable", cancelSteamInstall:"cancel_steam_install",
    cancelInstall:"cancel_install", uninstallGame:"uninstall_game",
  })) {
    const row = api.split("\n").find(line => line.trim().startsWith(method + ": ("));
    assert.ok(row?.includes('call("' + command + '"'), method);
  }
  const code = file => read("../src-tauri/src/" + file).split("#[cfg(test)]")[0]
    .split("\n").filter(line => !line.trim().startsWith("//")).join("\n");
  for (const file of ["steam_install_client.rs", "steam_install_client.js",
    "steam_update_client.rs", "steam_removal.rs"]) {
    assert.doesNotMatch(code(file), /steam:\/\//i, file);
  }
  // Removing a game has the same last step as installing one: on a PC where Steam offers no connection,
  // Steam's own window does it, opened by one address in one place.
  const removal = code("uninstall.rs");
  assert.deepEqual(removal.match(/steam:\/\/[^"]*/gi), ["steam://uninstall/{appid}"]);
  assert.match(between(removal, "UninstallRequest::Unsupported =>", "UninstallRequest::Prompted"), /follow_client_window[\s\S]*steam:\/\/uninstall\/\{appid\}[\s\S]*handed to Steam's own window/);
  // A new install is Aster's own work: its Steam session first, then Steam's wizard answered
  // through a connection Steam already offers. Steam's own window is the one exception, the
  // last step when neither exists, opened by one address in one place and named in the row.
  const install = code("steam_install.rs");
  assert.deepEqual(install.match(/steam:\/\/[^"]*/gi), ["steam://install/{appid}"]);
  const handOver = between(install, "fn hand_over(", "\nfn submit(");
  assert.match(handOver, /steam:\/\/install\/\{appid\}/);
  assert.match(handOver, /install handed to Steam's own window/);
  assert.match(handOver, /state: "client"\.into\(\)/);
  assert.match(install, /if own_session \{ Route::Direct \} else if connection \{ Route::Wizard \} else \{ Route::Handoff \}/);
  const start = between(install, "\npub fn start(", "#[test]");
  assert.equal(install.split("hand_over(").length - 1, 2, "one definition, one call");
  assert.ok(start.indexOf("aurelia_steam::install(") < start.indexOf("ticket.submit("));
  assert.ok(start.indexOf("ticket.submit(") < start.indexOf("hand_over(&app, &id, job, appid);"));
  assert.match(start.trimEnd(), /hand_over\(&app, &id, job, appid\);\s*\}\);\s*Ok\(\(\)\)\s*\}$/);
  assert.doesNotMatch(install + code("steam_update_client.rs"), /write\([^)]*cef-enable-remote-debugging|-cef-enable-debugging|--remote-debugging-port/);
  assert.match(read("./util.ts"), /case "client":\s*\/\/[^\n]*\n\s*if \(source === "steam"\) return t\("Confirm the installation in Steam's window"\);/);
  assert.doesNotMatch(source, /steam:\/\/|window\.open\s*\(|location\.(?:assign|replace)\s*\(/i);
});

test("Steam progress switches from network to disk without carrying over the rate or percentage", async () => {
  const handlers = [
    between(util, "export function speedText", "export function hash"),
    between(store, "function pace(", "async function rescanFresh"),
    "({ pace, installLabel, speedText });",
  ].join("\n").replace(/^export /gm, "");
  const { code } = await transformWithOxc(handlers, "progress.ts");
  const { pace, installLabel, speedText } = new Script(code).runInNewContext({
    t, locale: () => "en-US", Date: { now: () => 4000 },
  });
  const start = { id: "steam:42", state: "downloading", update: true, at: 2000, downloaded: 0, total: 1000, percent: 0 };
  const last = { ...start, downloaded: 989, percent: 98.9, speed: 500 };
  assert.equal(pace(start, start).at, start.at);
  assert.equal(pace(start, last).speed, 494.5);
  assert.equal(pace(last, { ...last, downloaded: 1000 }).speed, 0);
  assert.equal(pace(last, start).speed, 0);
  assert.equal(installLabel(last), "Downloading update… 98%");
  const applying = { ...last, state: "installing", downloaded: 0, total: 0 };
  assert.equal(installLabel(applying), "Installing…");
  assert.equal(installLabel({ ...applying, downloaded: 30, total: 1000 }), "Applying update… 3%");
  const total = 11_036_197_232;
  const almost = { ...last, total, downloaded: total - 420, percent: Math.fround(100 * (total - 420) / total) };
  assert.equal(almost.percent, 100);
  assert.equal(installLabel(almost), "Downloading update… 99%");
  assert.equal(installLabel({ ...almost, update: false }), "Downloading… 99%");
  assert.ok(pace({ ...start, total, downloaded: total - 1024 }, almost).speed > 0);
  assert.equal(installLabel({ ...almost, downloaded: total }), "Installing…");
  assert.equal(installLabel({ ...almost, state: "installing" }), "Applying update… 99%");
  assert.equal(installLabel({ ...almost, state: "installing", update: false }), "Installing… 99%");
  assert.equal(installLabel({ ...almost, id: "gog:1" }), "Installing…");
  assert.equal(speedText(99949), "99.9 kB/s");
  assert.equal(speedText(99950), "0.1 MB/s");
});
