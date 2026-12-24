import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("../src-tauri/src/steam_license_check.js", import.meta.url), "utf8");
const expires = 2000;
const launch = { appid: 42, action: 7, expires };
const install = { appid: 42, action: null, folder: 3, location: "E:\\Steam library", expires };
const action = {
  nGameActionID: 7, gameid: "42", strActionName: "LaunchApp", strTaskName: "ShowEula", bWaitingForUI: true,
};
const folder = { nFolderIndex: 3, bIsMounted: true, strFolderPath: install.location };
const manager = { eInstallState: 8, iInstallFolder: 3, currentAppID: 42, rgApps: [{ nAppID: 42 }] };

function mock(opts = {}) {
  let now = 1000;
  const calls = [];
  function step(label) {
    calls.push(label);
    if (opts.stall === label) now = expires;
    if (opts.error === label) throw new Error("Steam unavailable");
  }
  const SteamClient = {
    Apps: {
      async GetActiveGameActions() { step("active"); return opts.actions ?? [action]; },
    },
    InstallFolder: { async GetInstallFolders() { step("folders"); return opts.folders ?? [folder]; } },
    Installs: { async GetInstallManagerInfo() { step("manager"); return opts.manager ?? manager; } },
  };
  const check = runInNewContext("(" + source + ")", {
    SteamClient, Date: { now: () => now }, setTimeout, clearTimeout,
  });
  return { check, calls };
}

test("the action named by Steam's log is taken over, whatever its page leaves out", async () => {
  const { check, calls } = mock({ actions: [{ ...action, nGameActionID: 8 }, action] });
  assert.equal(await check(launch), true);
  assert.deepEqual(calls, ["active"]);
  // The names of an earlier step of the same launch, or none at all, or a list without it yet.
  for (const actions of [[{ ...action, strTaskName: "ShowLaunchOption" }], [{ ...action, bWaitingForUI: false }],
    [{ nGameActionID: 7 }], [{ ...action, gameid: 42 }], []]) {
    assert.equal(await mock({ actions }).check(launch), true);
  }
});

test("an action of another game or another kind, or listed twice, is left alone", async () => {
  for (const change of [{ gameid: "43" }, { gameid: "42other" }, { strActionName: "InstallApp" }]) {
    assert.equal(await mock({ actions: [{ ...action, ...change }] }).check(launch), false);
  }
  assert.equal(await mock({ actions: [action, action] }).check(launch), false);
});

test("installation confirms the exact mounted folder and a single title only", async () => {
  for (const info of [manager, { ...manager, rgAppIDs: manager.rgApps, rgApps: undefined }]) {
    const { check, calls } = mock({ manager: info });
    assert.equal(await check(install), true);
    assert.deepEqual(calls, ["folders", "manager"]);
  }
  for (const change of [{ currentAppID: 9 }, { iInstallFolder: 0 }, { eInstallState: 7 },
    { bIsBackupInstall: true }, { rgApps: undefined }, { rgAppIDs: [{ nAppID: 8 }] },
    { rgApps: [{ nAppID: 42 }, { nAppID: 43 }] }, { rgApps: [{ nAppID: 44 }] }]) {
    assert.equal(await mock({ manager: { ...manager, ...change } }).check(install), false);
  }
});

test("unmounted, ambiguous or remapped libraries stop before the manager query", async () => {
  for (const folders of [[], [folder, folder], [{ ...folder, bIsMounted: false }],
    [{ ...folder, strFolderPath: "D:\\Other" }], [{ ...folder, nFolderIndex: 4 }]]) {
    const { check, calls } = mock({ folders });
    assert.equal(await check(install), false);
    assert.deepEqual(calls, ["folders"]);
  }
});

test("malformed and expired requests never reach Steam", async () => {
  for (const bad of [{ appid: 0 }, { action: undefined }, { action: 0 }, { action: "7" },
    { expires: 1000 }, { expires: undefined }, { expires: Infinity }]) {
    const { check, calls } = mock();
    assert.equal(await check({ ...launch, ...bad }), false);
    assert.deepEqual(calls, []);
  }
});

test("late or failed responses at any point cannot authorize a license", async () => {
  for (const [request, steps] of [[launch, ["active"]], [install, ["folders", "manager"]]]) {
    for (const step of steps) {
      for (const reason of ["stall", "error"]) {
        const { check, calls } = mock({ [reason]: step });
        // A launch is named by Steam's log: its list failing takes nothing away from that.
        assert.equal(await check(request), request === launch && reason === "error");
        assert.equal(calls.at(-1), step);
      }
    }
  }
});

test("a list Steam cannot give, or gives in another shape, leaves the word to its log", async () => {
  for (const actions of [new Set([action]), { length: 1 }, "x7"]) {
    assert.equal(await mock({ actions }).check(launch), true);
  }
  assert.equal(await mock({ actions: new Set([{ ...action, gameid: "43" }]) }).check(launch), false);
  assert.equal(await mock({ error: "active" }).check({ ...launch, held: true }), true);
});

test("a license held by Aster is invalidated by a new launch or a surviving original action", async () => {
  const request = { ...launch, held: true };
  for (const actions of [[], [{ ...action, nGameActionID: 8, gameid: "43" }]]) {
    assert.equal(await mock({actions}).check(request), true);
  }
  for (const actions of [[action], [null], [{}], [{...action, gameid:"43"}],
    [{...action, nGameActionID:9}], [{...action, gameid:42,nGameActionID:9}]]) {
    assert.equal(await mock({actions}).check(request), false);
  }
});
