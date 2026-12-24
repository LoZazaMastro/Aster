import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import test from "node:test";
import { runInNewContext } from "node:vm";

// Exercise the exact client request against a local Steam Downloads test double.
const rust = readFileSync(new URL("../src-tauri/src/steam_update_client.rs", import.meta.url), "utf8");
const body = rust.slice(rust.indexOf("fn queue_expression("), rust.indexOf("pub(crate) async fn queue_updates("));
const expression = body.match(/"(\(location[\s\S]+?\}\}\)\(\))"/)[1].replaceAll("{{", "{").replaceAll("}}", "}");

async function batch(ids, initial, options = {}) {
  let items = initial, publish, now = 0, closed = 0;
  const calls = [];
  const emit = next => {
    items = next;
    publish(null, [{ remote_client_id: "0", item_data: next }]);
  };
  const handle = () => ({ unregister() { closed++; } });
  const Downloads = {
    RegisterForDownloadItems(cb) { publish = cb; emit(initial); return handle(); },
    RegisterForDownloadOverview(cb) { cb({ paused: !!options.paused, update_appid: options.current }); return handle(); },
    QueueAppUpdate(id, device) {
      assert.equal(device, "0");
      calls.push(["queue", id]);
      options.onQueue?.(id, emit);
    },
    SetQueueIndex(id, index, device) {
      assert.equal(device, "0");
      calls.push(["index", id, index]);
      if (!options.ignore) emit(items.map(item => item.appid === id ? { ...item, queue_index: index } : item));
    },
    ResumeAppUpdate(id, device) {
      assert.equal(device, "0");
      calls.push(["resume", id]);
    },
  };
  const result = await runInNewContext(expression.replace("{list}", ids.join(",")).replace("{ready_ms}", "5000"), {
    location: { origin: "{PAGE}", pathname: "" }, document: { title: "SharedJSContext" },
    SteamClient: { Downloads }, Date: { now: () => now },
    setTimeout(cb, delay) { now += delay; options.tick?.(now, emit); cb(); },
  });
  assert.equal(closed, 2);
  return { calls, started: Array.from(result.started) };
}

test("Steam leaves a foreign queue head alone, including a manual pause", async () => {
  for (const paused of [true, false]) {
    const result = await batch([7], [{ appid: 4, queue_index: 0, paused }, { appid: 7 }]);
    assert.deepEqual(result, { calls: [["queue", 7], ["index", 7, 1]], started: [7] });
  }
});

test("Steam waits for the full local list and resumes only its own new head", async () => {
  const result = await batch([9, 7], [], { tick(now, emit) {
    if (now === 150) emit([{ appid: 7 }]);
    if (now === 300) emit([{ appid: 7 }, { appid: 9 }]);
  } });
  assert.deepEqual(result, {
    calls: [["queue", 9], ["index", 9, 0], ["queue", 7], ["index", 7, 1], ["resume", 9]],
    started: [9, 7],
  });
});

test("Steam ignores completed, absent or manually paused games and respects global pause", async () => {
  const result = await batch([1, 2, 3, 4], [
    { appid: 1, paused: true }, { appid: 2, completed: true }, { appid: 4 },
  ], { paused: true });
  assert.deepEqual(result, { calls: [["queue", 4], ["index", 4, 0]], started: [4] });
});

test("Steam reports only confirmed work, including a fast completion and a partial refusal", async () => {
  const result = await batch([1, 2], [{ appid: 1 }, { appid: 2 }], {
    ignore: true, onQueue(id, emit) {
      if (id === 1) emit([{ appid: 1, completed: true }, { appid: 2 }]);
    },
  });
  assert.deepEqual(result, { calls: [["queue", 1], ["queue", 2], ["index", 2, 0]], started: [1] });
});

test("Steam never resumes an unconfirmed head or one paused while queueing", async () => {
  for (const ignore of [true, false]) {
    const result = await batch([7], [{ appid: 7 }], {
      ignore, onQueue(id, emit) { if (!ignore) emit([{ appid: id, paused: true }]); },
    });
    assert.deepEqual(result.started, []);
    assert.ok(!result.calls.some(([op]) => op === "resume"));
  }
});

test("Only actionable updates are submitted, without opening a client menu", () => {
  const file = readFileSync(new URL("./components/Activities.tsx", import.meta.url), "utf8");
  const handler = file.slice(file.indexOf("const activate = (entry:"), file.indexOf("// R3 is a shortcut"));
  const calls = [];
  const activate = runInNewContext(stripTypeScriptTypes(handler + "\nactivate;"), {
    startingUpdate: () => false, startStoreUpdate: game => calls.push(game.source),
  });
  for (const [source, actionable] of [["steam", false], ["steam", true], ["gog", false], ["epic", true]]) {
    activate({ kind: "update", game: { source, actionable } });
  }
  assert.deepEqual(calls, ["steam", "epic"]);
});

test("One update appends behind a transfer that arrived during submission", async () => {
  const result = await batch([7], [{ appid: 4, active: true }, { appid: 7 }], {
    onQueue(id, emit) { emit([{ appid: 4, active: true }, { appid: 5, queue_index: 0 }, { appid: id }]); },
  });
  assert.deepEqual(result, { calls: [["queue", 7], ["index", 7, 1]], started: [7] });
});

test("An overview-only pause does not turn a single update into Resume", async () => {
  const result = await batch([7], [{ appid: 7, active: true, queue_index: 0 }], { paused: true, current: 7 });
  assert.deepEqual(result, { calls: [], started: [] });
});

test("Steam submissions are not blocked by another title's paused transfer", async () => {
  const file = readFileSync(new URL("./store.ts", import.meta.url), "utf8");
  const source = file.slice(file.indexOf("async function runNextStoreUpdate("), file.indexOf("function finishStoreUpdate("));
  const pending = [{ source: "steam", id: "steam:7" }, { source: "xbox", id: "xbox:1" }];
  const called = [];
  const submit = runInNewContext(stripTypeScriptTypes(source + "\nrunNextStoreUpdate;"), {
    installSnapshotReady: true, storeUpdateQueue: pending,
    get: () => ({ installs: { "steam:7": { state: "pending" } } }),
    nativeStoreUpdates: new Map([["steam:4", "steam"]]), currentStoreUpdates: new Map([["steam", "steam:4"]]),
    removeQueuedStoreUpdate(id) {
      const index = pending.findIndex(item => item.id === id);
      return index >= 0 && !!pending.splice(index, 1).length;
    },
    api: { async startSteamUpdate(id) { called.push(id); } },
  });
  await submit("steam");
  await submit("steam");
  assert.deepEqual(called, ["steam:7"]);
  assert.deepEqual(pending, [{ source: "xbox", id: "xbox:1" }]);
});

test("Explicit resume accepts a queued or quickly completed title without disturbing another download", async () => {
  const body = rust.slice(rust.indexOf("fn transfer_expression("), rust.indexOf("pub(crate) async fn continue_transfer("));
  const request = body.match(/"(\(location[\s\S]+?\}\}\)\(\))"/)[1]
    .replaceAll("{{", "{").replaceAll("}}", "}").replaceAll("{appid}", "7").replace("{pause}", "false").replace("{managed}", "false");
  for (const [initial, after, shouldResume] of [
    [{ paused: true, queue_index: 0 }, { queue_index: 1 }, true],
    [{ paused: true }, { completed: true }, true],
    [{ completed: true }, {}, false],
    [{ queue_index: 1 }, {}, false],
    [{ active: true }, {}, false],
  ]) {
    let push, closed = 0;
    const calls = [];
    const handle = () => ({ unregister() { closed++; } });
    const Downloads = {
      RegisterForDownloadItems(cb) {
        push = item => cb(null, [{ remote_client_id: "0", item_data: [{ appid: 4, active: true }, { appid: 7, ...item }] }]);
        push(initial);
        return handle();
      },
      RegisterForDownloadOverview(cb) { cb({ update_appid: 4, paused: false }); return handle(); },
      ResumeAppUpdate(id, device) { calls.push([id, device]); push(after); },
    };
    const accepted = await runInNewContext(request, {
      location: { origin: "{PAGE}", pathname: "" }, document: { title: "SharedJSContext" },
      SteamClient: { Downloads },
    });
    assert.equal(accepted, true);
    assert.equal(closed, 2);
    assert.deepEqual(calls, shouldResume ? [[7, "0"]] : []);
  }
});

test("A managed resume cannot preempt another active or earlier title", async () => {
  const body = rust.slice(rust.indexOf("fn transfer_expression("), rust.indexOf("pub(crate) async fn continue_transfer("));
  const expr = body.match(/"(\(location[\s\S]+?\}\}\)\(\))"/)[1]
    .replaceAll("{{", "{").replaceAll("}}", "}").replaceAll("{appid}", "7")
    .replace("{pause}", "false").replace("{managed}", "true");
  for (const [pos, other, expected] of [
    [0, {queue_index: 1}, true], [0, {queue_index: 0}, false], [1, {queue_index: 0}, false],
    [0, {active: true}, false], [-1, {queue_index: 1}, false], [-1, {paused: true}, true],
  ]) {
    const calls = [];
    let callback;
    const handle = { unregister() {} };
    const Downloads = {
      RegisterForDownloadItems(cb) {
        callback = item => cb(null, [{remote_client_id: "0", item_data: [{appid: 4, ...other}, {appid: 7, ...item}]}]);
        callback({paused: true, queue_index: pos});
        return handle;
      },
      RegisterForDownloadOverview(cb) { cb({update_appid: 0, paused: false}); return handle; },
      ResumeAppUpdate(id, device) { calls.push([id, device]); callback({active: true}); },
    };
    const accepted = await runInNewContext(expr, {
      location: {origin: "{PAGE}", pathname: ""}, document: {title: "SharedJSContext"}, SteamClient: {Downloads},
    });
    assert.equal(accepted, expected);
    assert.deepEqual(calls, expected ? [[7, "0"]] : []);
  }
});

test("Pause only targets the selected active local download, never another game or installation phase", async () => {
  const body = rust.slice(rust.indexOf("fn transfer_expression("), rust.indexOf("pub(crate) async fn continue_transfer("));
  const request = body.match(/"(\(location[\s\S]+?\}\}\)\(\))"/)[1]
    .replaceAll("{{", "{").replaceAll("}}", "}").replaceAll("{appid}", "7").replace("{pause}", "true").replace("{managed}", "false");
  for (const [local, current, phase, accepts] of [
    [{ active: true }, 7, "Downloading", true],
    [{ active: true }, 4, "Downloading", false],
    [{ active: true }, 7, "Committing", false],
    [{ queue_index: 1 }, 4, "Downloading", false],
    [null, 7, "Downloading", false],
  ]) {
    let push, closed = 0, now = 0;
    const calls = [];
    const handle = () => ({ unregister() { closed++; } });
    const Downloads = {
      RegisterForDownloadItems(cb) {
        push = item => cb(null, [
          { remote_client_id: "99", item_data: [{ appid: 7, active: true }] },
          { remote_client_id: "0", item_data: item ? [{ appid: 7, ...item }] : [] },
        ]);
        push(local);
        return handle();
      },
      RegisterForDownloadOverview(cb) { cb({ update_appid: current, update_state: phase }); return handle(); },
      PauseAppUpdate(id, device) { calls.push([id, device]); push({ paused: true }); },
    };
    const accepted = await runInNewContext(request, {
      location: { origin: "{PAGE}", pathname: "" }, document: { title: "SharedJSContext" },
      SteamClient: { Downloads }, Date: { now: () => now }, setTimeout(cb, delay) { now += delay; cb(); },
    });
    assert.equal(accepted, accepts);
    assert.equal(closed, 2);
    assert.deepEqual(calls, accepts ? [[7, "0"]] : []);
  }
});

const activity = readFileSync(new URL("./activityTransfers.ts", import.meta.url), "utf8");
const holdSource = activity.slice(activity.indexOf("export type GameplayHold")).replaceAll("export ", "");
const steamGameplayHold = runInNewContext(stripTypeScriptTypes(holdSource + "\nsteamGameplayHold;"));

test("Steam gameplay does not relabel a queued item or an active transfer", () => {
  const item = { id: "steam:1", state: "pending" };
  assert.equal(steamGameplayHold(item, true, 1), undefined);
  const waiting = { ...item, at: 1000, downloaded: 99, total: 100 };
  assert.equal(steamGameplayHold(waiting, true, 16000), undefined);
  assert.equal(steamGameplayHold({ ...waiting, downloaded: 0 }, true, 16000), undefined);
  assert.equal(steamGameplayHold({ ...waiting, queuePosition: 1 }, true, 16000), undefined);
  assert.equal(steamGameplayHold(item, false, 1), undefined);
  assert.equal(steamGameplayHold({ ...item, queuePosition: 1 }, true, 1), undefined);
  assert.equal(steamGameplayHold({ ...item, id: "gog:1" }, true, 1), undefined);
  assert.equal(steamGameplayHold({ ...item, state: "paused" }, true, 1), "paused");
  const download = { ...item, state: "downloading", at: 1000 };
  assert.equal(steamGameplayHold(download, true, 15999), undefined);
  assert.equal(steamGameplayHold(download, true, 16000), "idle");
});

test("The activity panel offers only Steam controls confirmed by the live local client", () => {
  const file = readFileSync(new URL("./activityRows.ts", import.meta.url), "utf8");
  const source = file.slice(file.indexOf("const installPhases"), file.indexOf("  for (const job of cinema)"))
    .replace("export function", "function");
  const installs = Object.fromEntries([
    ["downloading", true], ["paused", true], ["downloading", false], ["paused", false], ["installing", true],
  ].map(([state, steamControls], index) => {
    const id = "steam:" + (index + 1);
    return [id, { id, state, steamControls }];
  }));
  const util = readFileSync(new URL("./util.ts", import.meta.url), "utf8");
  const progress = util.slice(util.indexOf("function steamBytesKnown"), util.indexOf("export function hash")).replaceAll("export ", "");
  const { downloadComplete, installBarPercent } = runInNewContext(stripTypeScriptTypes(progress + "\n({ downloadComplete, installBarPercent });"));
  const total = 11_036_197_232;
  Object.assign(installs["steam:1"], { downloaded: total - 420, total, percent: 100 });
  Object.assign(installs["steam:3"], { downloaded: total, total, percent: 100 });
  Object.assign(installs["steam:5"], { downloaded: 30, total: 120, percent: 74 });
  assert.ok(installBarPercent(installs["steam:1"]) < 100);
  assert.equal(installBarPercent(installs["steam:3"]), undefined);
  assert.equal(installBarPercent(installs["steam:5"]), 25);
  assert.equal(installBarPercent({ ...installs["steam:5"], downloaded: 0 }), undefined);
  assert.equal(installBarPercent({ ...installs["steam:5"], state: "pending", total: 0 }), undefined);
  const calls = [];
  const rows = runInNewContext(stripTypeScriptTypes(source + "\nreturn rows; }\nuseActivityRows();"), {
    downloadComplete, installBarPercent,
    steamGameplayHold, useStore: select => select({ installs, running: [] }), useCinemaDownloadActivity: () => [], useBatchQueue: () => ({}),
    useActivityTransfers: () => ({}), useTextureJob: () => null,
    gameById: id => ({ id, source: "steam", art: { cover: [] } }), t: text => text,
    activityProgress: (done, total) => ({ done, total }), canStopLauncherWait: () => false, launcherInstallStatus() {}, installLabel() {},
    pauseSteamTransfer: id => calls.push(["pause", id]), resumeSteamTransfer: id => calls.push(["resume", id]),
  });
  assert.equal(rows[0].state, "running");
  assert.equal(rows[2].state, "processing");
  assert.equal(rows[2].progress, undefined);
  assert.equal(rows[4].progress.done, 30);
  assert.equal(rows[4].progress.total, 120);
  assert.equal(rows[0].action.kind, "pause");
  rows[0].action.run();
  rows[1].resume();
  assert.ok(rows.slice(2).every(row => !row.action && !row.resume));
  assert.deepEqual(calls, [["pause", "steam:1"], ["resume", "steam:2"]]);
});

test("A late Steam pause is confirmed once, only for the same local game", async () => {
  const body = rust.slice(rust.indexOf("fn transfer_expression("), rust.indexOf("pub(crate) async fn continue_transfer("));
  const request = body.match(/"(\(location[\s\S]+?\}\}\)\(\))"/)[1]
    .replaceAll("{{", "{").replaceAll("}}", "}").replaceAll("{appid}", "7").replace("{pause}", "true").replace("{managed}", "false");
  for (const result of ["paused", "stuck", "removed", "completed", "other", "no-ack", "lag", "lost", "early", "late", "direct", "refused"]) {
    let now = 0, closed = 0, calls = 0, items, overview;
    const handle = () => ({ unregister() { closed++; } });
    const Downloads = {
      RegisterForDownloadItems(cb) {
        items = row => cb(null, [{ remote_client_id: "0", item_data: row ? [{ appid: 7, ...row }] : [] }]);
        items({ active: true });
        return handle();
      },
      RegisterForDownloadOverview(cb) {
        overview = (state, id = 7) => cb({ update_appid: id, update_state: state });
        overview("Downloading");
        return handle();
      },
      PauseAppUpdate(id, device) {
        assert.deepEqual([id, device], [7, "0"]);
        calls++;
        if (result === "refused") return false;
        if (result !== "no-ack" && result !== "late" && result !== "direct") overview("Stopping");
      },
    };
    const accepted = await runInNewContext(request, {
      location: { origin: "{PAGE}", pathname: "" }, document: { title: "SharedJSContext" },
      SteamClient: { Downloads }, Date: { now: () => now },
      setTimeout(cb, delay) {
        now += delay;
        if (result === "direct" && now === 7350) items({ paused: true });
        if (result === "late" && now === 7350) overview("Stopping");
        if ((result === "early" && now === 5850) || (result === "lag" && now === 8250)) overview("None");
        if (result === "lost" && now === 2700) { items(null); items({ paused: true }); overview("None"); }
        if (now === 9600) {
          if (result === "lag" || result === "early") items({ paused: true });
          if (result === "late" || result === "paused") { items({ paused: true }); overview("None"); }
          if (result === "completed") items({ completed: true });
          if (result === "removed") items(null);
          if (result === "other") overview("Downloading", 8);
        }
        cb();
      },
    });
    assert.equal(accepted, ["paused", "early", "lag", "late", "direct"].includes(result), result);
    assert.equal(now, ({ stuck: 18000, other: 18000, "no-ack": 9000, direct: 7350, lost: 2700, refused: 0 })[result] ?? 9600, result);
    assert.equal(closed, 2);
    assert.equal(calls, 1);
  }
});

test("a second pause or resume waits for Steam's answer to the first", async () => {
  const code = readFileSync(new URL("./store.ts", import.meta.url), "utf8");
  const start = code.indexOf("const pendingSteamControls =");
  const end = code.indexOf("async function runNextStoreUpdate(", start);
  assert.ok(start >= 0 && end > start, "store.ts keeps one Steam control per title");
  const body = stripTypeScriptTypes(code.slice(start, end));
  const calls = [], toasts = [], pending = [];
  const reply = name => id => { calls.push([name, id]); const r = Promise.withResolvers(); pending.push(r); return r.promise; };
  const { pause, resume } = runInNewContext(body.replace(/export /g, "") + "\n({ pause: pauseSteamTransfer, resume: resumeSteamTransfer })", {
    api: { cancelInstall: reply("pause"), resumeSteamTransfer: reply("resume") },
    toast: (...args) => toasts.push(args), errorText: String, t: s => s, gameById: () => undefined, Set,
  });
  pause("steam:1"); pause("steam:1"); resume("steam:1"); pause("steam:2");
  assert.deepEqual(calls, [["pause", "steam:1"], ["pause", "steam:2"]]);
  pending[0].reject("Steam is busy");
  await new Promise(done => setTimeout(done, 0));
  assert.equal(toasts.length, 1);
  resume("steam:1");
  assert.deepEqual(calls.at(-1), ["resume", "steam:1"]);
  pending[1].resolve();
  pending[2].resolve();
  await new Promise(done => setTimeout(done, 0));
  pause("steam:1");
  assert.deepEqual(calls.slice(2), [["resume", "steam:1"], ["pause", "steam:1"]]);
  pending[3].resolve();
});


// Rejection of an earlier request cannot own the row of its replacement.
test("Only a Steam request's own pending row can be removed by its reply", async () => {
  const file = readFileSync(new URL("./store.ts", import.meta.url), "utf8");
  const source = file.slice(file.indexOf("export async function startInstall("), file.indexOf("function finishStoreUpdate("))
    .replaceAll("export ", "");
  const make = () => {
    const state = { installs: {}, uninstalling: [] };
    const game = { id: "steam:7", name: "Game", source: "steam", installed: true };
    const update = { id: game.id, source: "steam", actionable: true };
    const notices = [], api = {};
    let release, reject;
    const deferred = new Promise((ok, no) => { release = ok; reject = no; });
    const functions = runInNewContext(stripTypeScriptTypes(source + "\ninstallSnapshotReady = true; ({ startInstall, startStoreUpdate, startSteamUpdates })"), {
      get: () => state, set: change => Object.assign(state, change(state)), gameById: () => game,
      dropInstall: id => { delete state.installs[id]; }, api, toast: text => notices.push(text),
      installStarts: new Map(), rememberInstalls() {}, isCatalog: () => false,
      checkAccess: () => deferred, launcherInstallFeedback: () => null, t: v => v, errorText: String,
    });
    return { ...functions, state, game, update, notices, api, deferred, release, reject };
  };
  for (const phase of ["pending", "downloading", "paused", "done", null]) {
    const s = make();
    s.api.startSteamUpdate = () => s.deferred;
    s.startStoreUpdate(s.update);
    const fresh = { ...s.state.installs[s.game.id], state: phase, queuePosition: 2 };
    if (phase) s.state.installs[s.game.id] = fresh;
    s.reject("superseded");
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(s.state.installs[s.game.id], phase ? fresh : undefined);
    assert.equal(s.notices.length, phase ? 0 : 1);
  }
  for (const fail of [true, false]) {
    const s = make();
    s.api.queueSteamUpdates = () => s.deferred;
    const request = s.startSteamUpdates([s.update, s.update]);
    const fresh = { ...s.state.installs[s.game.id] };
    s.state.installs[s.game.id] = fresh;
    if (fail) s.reject("superseded"); else s.release([]);
    await request;
    assert.equal(s.state.installs[s.game.id], fresh);
    assert.equal(s.notices.length, 0);
  }
  const s = make();
  s.api.queueSteamUpdates = ids => { assert.equal(ids.length, 2); return []; };
  await s.startSteamUpdates([s.update, s.update, { ...s.update, id: "steam:8" }]);
  assert.equal(Object.keys(s.state.installs).length, 0);
  assert.equal(s.notices.length, 1);
  for (const access of [true, false, "refused"]) {
    const f = make();
    let requests = 0;
    f.api.installGame = () => { requests++; return f.deferred; };
    const request = f.startInstall({ ...f.game, installed: false }, access === "refused");
    const fresh = { ...f.state.installs[f.game.id], queuePosition: 1 };
    f.state.installs[f.game.id] = fresh;
    if (access === "refused") f.reject("superseded"); else f.release(access);
    await request;
    assert.equal(f.state.installs[f.game.id], fresh);
    assert.equal(f.notices.length, 0);
    assert.equal(requests, access === "refused" ? 1 : 0);
  }
});
