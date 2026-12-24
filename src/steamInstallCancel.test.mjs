import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { stripTypeScriptTypes } from "node:module";
import { runInNewContext } from "node:vm";

function section(file, first, last, suffix = "") {
  const code = readFileSync(new URL(file, import.meta.url), "utf8");
  const start = code.indexOf(first);
  const end = code.indexOf(last, start);
  assert.ok(start >= 0 && end > start);
  return stripTypeScriptTypes(code.slice(start, end) + suffix);
}
const cancel = section("./components/SteamInstallCancel.tsx", "function candidate(", "/** Steam also");
const progress = section("./store.ts", "async function installProgress(", "export function sourceLabel(");
const game = { id:"steam:42", name:"Test", source:"steam", installed:false };
const active = { id:game.id, state:"downloading", steamControls:true, downloaded:5, total:10, percent:50 };

test("only a fresh controllable Steam transfer may ask the client about cancellation", () => {
  const candidate = runInNewContext(cancel + "\ncandidate");
  assert.equal(candidate(game, active), game.id);
  assert.equal(candidate(game, {...active,state:"paused"}), game.id);
  const queued = {...active, state:"pending", steamControls:false, steamCancelable:false, queuePosition:2};
  assert.equal(candidate(game, queued), game.id);
  assert.equal(candidate(game, {...queued,queuePosition:0}), undefined);
  assert.equal(candidate(game, {...queued,update:true}), undefined);
  for (const change of [{id:"steam:43"}, {steamControls:false}, {steamCancelable:false}, {update:true}, {downloaded:10}, {percent:100},
    {state:"done"}, {state:"pending"}, {state:"installing"}, {state:"canceling"}]) {
    assert.equal(candidate(game, {...active,...change}), undefined);
  }
  assert.equal(candidate({...game,installed:true},active), undefined);
  assert.equal(candidate({...game,source:"epic"},active), undefined);
  assert.equal(candidate(game,undefined), undefined);
});

test("the cancel action recovers on a fresh eligibility signal without a phase or byte change", async () => {
  const hook = section("./components/SteamInstallCancel.tsx", "function useSteamInstallCancel(", "const close =",
    "return { ask, asking }; }");
  const values = [], checks = [];
  let slot, deps, cleanup;
  const run = runInNewContext(cancel + hook + "\nuseSteamInstallCancel", {
    useState() {
      const index = slot++;
      return [values[index], value => { values[index] = value; }];
    },
    useEffect(callback, next) {
      if (deps && next.every((value, i) => Object.is(value, deps[i]))) return;
      cleanup?.();
      deps = next;
      cleanup = callback();
    },
    api: { steamInstallWithdrawal(id) { return this.steamInstallCancelable(id); }, steamInstallCancelable(id) {
      assert.equal(id, game.id);
      const request = Promise.withResolvers();
      checks.push(request);
      return request.promise;
    } },
  });
  const render = async (steamCancelable, extra = {}) => {
    const transfer = { ...active, steamCancelable, ...extra };
    slot = 0;
    run(game, transfer);
    await Promise.resolve();
    slot = 0;
    return run(game, transfer);
  };
  assert.equal((await render(false)).ask, undefined);
  assert.equal(checks.length, 0);
  assert.equal((await render(true)).ask, undefined);
  checks[0].resolve(true);
  (await render(true)).ask();
  assert.equal((await render(true)).asking.id, game.id);
  assert.equal(checks.length, 1);
  assert.equal((await render(false)).ask, undefined);
  assert.equal((await render(true)).asking, undefined);
  checks[1].resolve(true);
  assert.equal(typeof (await render(true)).ask, "function");
  const queued = { state:"pending", steamControls:false, queuePosition:2 };
  assert.equal((await render(false, queued)).ask, undefined);
  checks[2].resolve("123");
  assert.equal(typeof (await render(false, queued)).ask, "function");
  assert.equal(checks.length, 3);
  cleanup?.();
});

test("cancel sends one explicit command, preserves progress on failure and refuses a late update", async () => {
  const calls = [], notices = [];
  let reject;
  const installs = { [game.id]:active };
  const discard = runInNewContext(cancel + "\ndiscard", {
    gameById:()=>game, useStore:{ getState:()=>({installs}) },
    api:{ cancelSteamInstall:(id,queuedOnly)=>{ calls.push([id,queuedOnly]); return new Promise((_,no)=>{reject=no;}); } },
    toast:message=>notices.push(message), errorText:String,
  });
  await discard(game.id,true);
  assert.deepEqual(calls, []);
  const first = discard(game.id,false);
  await discard(game.id,false);
  assert.deepEqual(calls, [[game.id,false]]);
  reject("Not confirmed");
  await first;
  assert.equal(installs[game.id], active);
  assert.deepEqual(notices, ["Not confirmed"]);
  installs[game.id] = {...active, steamCancelable:false};
  await discard(game.id,false);
  assert.deepEqual(calls, [[game.id,false]]);
  installs[game.id] = {...active, update:true};
  await discard(game.id,false);
  assert.deepEqual(calls, [[game.id,false]]);
  installs[game.id] = {...active, state:"pending", steamControls:false, queuePosition:2};
  await discard(game.id,false);
  assert.deepEqual(calls, [[game.id,false]]);
  await discard(game.id,true);
  assert.deepEqual(calls, [[game.id,false]]);
  const remove = discard(game.id,true,"123");
  assert.deepEqual(calls, [[game.id,false],[game.id,true]]);
  reject("Queue changed");
  await remove;
  assert.deepEqual(notices, ["Not confirmed", "Queue changed"]);
});

test("confirmation of an older queue entry cannot withdraw a new request for the same title", async () => {
  const calls = [], notices = [];
  const transfer = { ...active, state:"pending", queuePosition:2, steamControls:false };
  const discard = runInNewContext(cancel + "\ndiscard", {
    gameById:()=>game, useStore:{ getState:()=>({installs:{ [game.id]:transfer }}) },
    api:{ async cancelSteamInstall(id,queuedOnly,withdrawal) {
      calls.push([id,queuedOnly,withdrawal]);
      if (withdrawal !== "new") throw new Error("Queue changed");
    } },
    toast:message=>notices.push(message), errorText:e=>e.message,
  });
  await discard(game.id,true,"old");
  assert.deepEqual(notices,["Queue changed"]);
  assert.deepEqual(calls,[[game.id,true,"old"]]);
  await discard(game.id,true,"new");
  assert.deepEqual(calls.at(-1),[game.id,true,"new"]);
  assert.equal(notices.length,1);
});

async function complete(before, after, published=true, update=before.installed) {
  const events=[];
  const id=before.id;
  const state={games:[before], installs:{[id]:active}, detailsId:id};
  const context={
    gameById:()=>before, get:()=>state, installSnapshotReady:true, installStarts:new Map(before.installed && !update ? [] : [[id,42]]),
    removeQueuedStoreUpdate(){}, finishStoreUpdate(){}, isCatalog:()=>false, ownCopy:()=>undefined,
    libraryScanVersion:8,
    set:(f)=>Object.assign(state, typeof f==="function"?f(state):f), rememberInstalls(){},
    dropInstall:()=>{delete state.installs[id];},
    rescanFresh:async()=>{events.push("scan");state.games=after;if(published) context.libraryScanVersion++;},
    gameDownloadNotice:(row,title)=>events.push([row.id,title]), recordInstalled:async row=>events.push(["record",row.id]),
  };
  await runInNewContext(progress + "\ninstallProgress",context)({id,state:"done",update});
  return events;
}

test("Steam requires a refreshed installed row for the exact ID before announcing success", async () => {
  const installed = {...game, installed:true};
  for (const after of [[],[game],[{...installed,id:"steam:43"}],[{...installed,source:"epic"}]]) {
    assert.deepEqual(await complete(game,after),["scan"]);
  }
  assert.deepEqual(await complete(installed,[installed],false),["scan"]);
  assert.deepEqual(await complete(game,[installed]),["scan",[game.id,"Download complete"],["record",game.id]]);
  assert.deepEqual(await complete(installed,[installed]),["scan",[game.id,"Update complete"]]);
  assert.deepEqual(await complete(installed,[installed],true,false),["scan"]);
  const epic={...game,source:"epic",id:"epic:42"};
  assert.deepEqual(await complete(epic,[{...epic,installed:true}]),[[epic.id,"Download complete"],"scan",["record",epic.id]]);
});

test("a finished install stays «done» until the library answers, then leaves", async () => {
  const id=game.id, state={games:[game], installs:{[id]:active}};
  let during, again=false, broken=false;
  const context={ gameById:()=>game, get:()=>state, installSnapshotReady:true, installStarts:new Map([[id,42]]),
    removeQueuedStoreUpdate(){}, finishStoreUpdate(){}, isCatalog:()=>false, ownCopy:()=>undefined, libraryScanVersion:1,
    set:(f)=>Object.assign(state, typeof f==="function"?f(state):f), rememberInstalls(){},
    dropInstall:()=>{ const {[id]:_, ...rest}=state.installs; state.installs=rest; },
    rescanFresh:async()=>{ during=state.installs[id]; if(again) state.installs={[id]:{...active,state:"pending"}};
      if(broken) throw new Error("scan failed"); state.games=[{...game,installed:true}]; context.libraryScanVersion++; },
    gameDownloadNotice(){}, recordInstalled:async()=>{} };
  const run=runInNewContext(progress+"\ninstallProgress",context);
  await run({id,state:"done",percent:100,downloaded:10,total:10});
  assert.equal(during.state,"done"); assert.equal(during.percent,100);
  assert.equal(state.installs[id],undefined); assert.equal(context.installStarts.has(id),false);
  again=true; state.installs={[id]:active};
  await run({id,state:"done",percent:100,downloaded:10,total:10});
  assert.equal(state.installs[id].state,"pending");
  again=false; broken=true; state.installs={[id]:active};
  await assert.rejects(run({id,state:"done",percent:100,downloaded:10,total:10}));
  assert.equal(state.installs[id],undefined);
});
