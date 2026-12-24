import {readFileSync} from "node:fs";
import {runInNewContext} from "node:vm";
import {stripTypeScriptTypes} from "node:module";
import assert from "node:assert/strict";
import test from "node:test";

const read=file=>readFileSync(new URL("./"+file,import.meta.url),"utf8").replaceAll("\r","");
const slice=(source,left,right)=>{
  const at=source.indexOf(left),end=source.indexOf(right,at);
  if(at<0||end<=at)throw Error(left);
  return source.slice(at,end);
};
const app=read("App.tsx"),center=read("controlCenterWindow.ts"),input=read("input.ts");
const menu=app.match(/<Menu target=\{([^}]+)\} hidden=\{([^}]+)\}/);
assert.ok(menu,"menu target and visibility");
const body = [
  input.match(/let guideScope = 0;/)[0],
  "let mainPointerTimer,restartPointerTimer,panel, inputPanelTicket, nativePanelTicket, nativeNavigation = [{}], inputWindow = window, inputFrame=0;",
  "let dashboard=false,dashboardReady=true,controlCenterTarget,centerOverDashboard=false;",
  "const promotion={current:undefined}, dashboardOpen={current:false},returningPanel={current:false};",
  "const setDashboard=(next)=>{dashboard=dashboardOpen.current=next},setDashboardReady=(next)=>{dashboardReady=next};",
  "let live=true,opening=false;",
  slice(center,"const surfaces","function observeSurfaces"),
  "let presenting,deadline,exit;const closingCurrent=()=>false;",
  slice(center,"export async function makeControlCenterWindow","export function requestControlCenterWindowClose"),
  slice(input,"export function bindPanelInput","let mainPointerTimer"),
  slice(input,"function acceptsPadInput()","\n}"+'\n')+"\n}",
  slice(input,"export function dispatch(","\n}"+'\n')+"\n}",
  slice(app,"const openDashboard = async","const fallback = () =>"),
  "function draw(){",
  slice(app,"const holdingCenter =", "const [dashboardEntry,"),
  "return {dashboard,ready:dashboardReady,target:"+menu[1]+",hidden:"+menu[2]+"};}",
  "({openDashboard,draw,controller:()=>inputWindow,canPad:acceptsPadInput,press:()=>dispatch('a'),",
  "signal(ticket){nativePanelTicket=ticket;},",
  "async attach(id){const root=await makeControlCenterWindow(id,()=>{if(controlCenterTarget===root)controlCenterTarget=undefined},()=>dashboardOpen.current&&promotion.current===root);",
  "presenting=undefined;delete root.dataset.preparing;controlCenterTarget=root;nativePanelTicket=id;return root;},",
  "drop:clearControlCenterWindow,current:controlCenterWindowTarget})",
].join("\n");
function lab() {
  const events=[], pending=[];
  const document={documentElement:{getAttribute(){}},querySelector(){},querySelectorAll(){return []},hasFocus:()=>true};
  function popup() {
    const child={closed:false,close(){this.closed=true;events.push("closed")},removeEventListener(){},addEventListener(name,fn){if(name==="pagehide")this.hide=fn},cancelAnimationFrame(){}};
    const ownerDocument=child.document={body:{inert:false},documentElement:{setAttribute(){}},hasFocus:()=>true};
    const target=child.root={dataset:{},ownerDocument,setAttribute(){}};
    ownerDocument.getElementById=()=>target;
    return child;
  }
  let cleanup;
  const window={document,location:{href:"http://tauri.localhost/"},open:popup,cancelAnimationFrame(){},clearTimeout(){},dispatchEvent(){events.push("leave")}};
  const ignore=()=>{},store={loaded:true,updating:false,overlay:"menu"};
  const api=runInNewContext(stripTypeScriptTypes(body.replace(/^export /gm,"")),{
    URL,AbortController,previousPopupFocus:{current:null},HTMLElement:class{},document,window,Event,performance:{now:()=>1},Promise,setTimeout:ignore,flushSync:op=>op(),
    markControlCenterStep:ignore,invoke:async()=>true,trackGuidePresentation:ignore,
    useLayoutEffect(effect){cleanup=effect()},restoreGuide:ignore,logDashboard:ignore,waitForNavigation:ignore,
    pausePad:ignore,bindInputWindow:ignore,scheduleInputFrame:ignore,markActivity(){events.push("press")},wake:()=>true,
    setDashboardPresent:ignore,setAsterDashboardFrame:ignore,setDashboardEntry:ignore,markNativeGuidePresentation:ignore,
    closeMusicStage:ignore,presentGuide:ticket=>new Promise(resolve=>pending.push({ticket,resolve})),
    useStore:{getState:()=>store,setState:value=>Object.assign(store,value)},projectionCovered:()=>false
  });
  return {api,events,pending,store,window,paint(){cleanup?.();cleanup=undefined;return api.draw();}};
}
test("Hold retains the original portal without routing a command into either view until ready",async()=>{
  const {api,events,pending,paint,window}=lab();
  const root=await api.attach(31),old=api.controller();
  assert.equal(paint().target,root);assert.ok(api.canPad());
  const done=api.openDashboard(31), frame=paint();
  assert.equal(frame.target,root);assert.equal(frame.hidden,false);assert.equal(frame.ready,false);
  assert.equal(old.closed,false);assert.equal(root.ownerDocument.body.inert,true);
  api.press();assert.equal(api.canPad(),false);
  await api.openDashboard(null);await api.openDashboard(31);
  assert.equal(pending.length,1);assert.deepEqual(events,[]);
  pending[0].resolve(true);await done;
  const ready=paint();
  assert.ok(ready.ready && ready.dashboard && ready.hidden && !ready.target);
  assert.equal(old.closed,true);assert.equal(api.current(),undefined);assert.equal(api.controller(),window);
  assert.equal(api.canPad(),true);api.press();assert.deepEqual(events,["closed","press"]);
});
test("A native popup closed before the reply releases the portal but keeps the dashboard",async()=>{
  const {api,pending,paint,store,window}=lab();
  await api.attach(31);const old=api.controller();
  const done=api.openDashboard(31);paint();
  old.closed=true;old.hide();
  assert.equal(api.current(),undefined);assert.equal(api.controller(),window);
  assert.equal(store.overlay,"menu");
  pending[0].resolve(true);await done;
  const frame=paint();
  assert.ok(frame.dashboard&&frame.ready&&api.canPad());
  assert.equal(store.overlay,"menu");
});
test("Losing the original popup outside a promotion still closes the menu",async()=>{
  const {api,store}=lab();
  await api.attach(31);const old=api.controller();
  old.closed=true;old.hide();
  assert.equal(api.current(),undefined);assert.equal(store.overlay,null);
});
test("Refusal leaves the same menu, input and original binding available for a retry",async()=>{
  const {api,events,pending,paint,store}=lab();
  const root=await api.attach(31),old=api.controller();
  const done=api.openDashboard(31);paint();pending[0].resolve(false);await done;
  const frame=paint();assert.equal(frame.target,root);assert.equal(frame.dashboard,false);
  assert.equal(old.closed,false);assert.equal(api.controller(),old);assert.equal(store.overlay,"menu");
  assert.ok(api.canPad());api.press();assert.deepEqual(events,["press"]);
  const retry=api.openDashboard(31);paint();pending[1].resolve(true);await retry;assert.equal(paint().ready,true);
});
for (const accepted of [true,false]) test("Stale IPC cannot close or steal the next popup, reply "+accepted,async()=>{
  const {api,pending,paint,store}=lab();
  await api.attach(31);const done=api.openDashboard(31);paint();
  api.drop(31);const root=await api.attach(32),fresh=api.controller();paint();
  assert.ok(api.canPad());pending[0].resolve(accepted);await done;
  const frame=paint();
  assert.equal(frame.dashboard,false);assert.equal(frame.target,root);assert.equal(api.current(),root);
  assert.equal(fresh.closed,false);assert.equal(api.controller(),fresh);assert.ok(api.canPad());assert.equal(store.overlay,"menu");
  api.signal(31);assert.equal(api.canPad(),false);
});
test("No detached popup keeps the original direct handoff",async()=>{
  const {api,paint,pending}=lab();const done=api.openDashboard(4);assert.ok(paint().hidden);
  pending[0].resolve(true);await done;assert.ok(paint().ready);
});
test("A superseding promotion cannot be released by a late success for the old ticket",async()=>{
  const {api,pending,paint,window}=lab();
  await api.attach(31);const stale=api.openDashboard(31);paint();
  api.drop(31);const root=await api.attach(32),fresh=api.controller();const next=api.openDashboard(32);paint();
  pending[0].resolve(true);await stale;
  const frame=paint();
  assert.equal(frame.target,root);assert.equal(api.current(),root);assert.equal(fresh.closed,false);
  assert.equal(api.controller(),fresh);assert.equal(api.canPad(),false);assert.equal(frame.ready,false);
  pending[1].resolve(true);await next;assert.equal(paint().ready,true);
  assert.equal(fresh.closed,true);assert.equal(api.controller(),window);assert.ok(api.canPad());
});
// Exercise the real DashboardVisit callback in the gap between pagehide and
// the IPC reply, including a late first window list with only Home in memory.
function dashboardCommands(ready,awaitingList,busy=false) {
  const panel=read("components/WindowDashboard.tsx");
  const handler=slice(panel,"useInput((a, repeat, _phase",",CENTER_PRIORITY, active);");
  const events=[];
  const onInput=runInNewContext(stripTypeScriptTypes(handler.slice("useInput(".length)),{
    ready,awaitingList,busy:{current:busy},clicked:{},viewRequest:{current:0},menu:null,
    current:{home:awaitingList},options:[{}],isTauri:false,chosenLinked:undefined,unfold:null,
    leave:()=>events.push("back"),switchTo:w=>events.push(w.home?"home":"game"),
    setMenu:value=>{if(value)events.push("menu")},setMonitor:()=>events.push("monitor"),
    move:()=>events.push("move"),
  });
  return {events,onInput};
}
test("Back remains available during promotion, but no unconfirmed selection runs",async()=>{
  const {api,pending,paint}=lab();
  await api.attach(31);const old=api.controller();
  const done=api.openDashboard(31);paint();
  old.closed=true;old.hide();
  const frame=paint();
  assert.ok(frame.dashboard&&!frame.ready&&api.canPad());
  const {events,onInput}=dashboardCommands(frame.ready,false);
  for(const a of ["a","menu","x","left","right"])onInput(a,false);
  onInput("b",true);onInput("b",false);
  assert.deepEqual(events,["back"]);
  pending[0].resolve(true);await done;
  const live=dashboardCommands(paint().ready,false);
  live.onInput("a",false);assert.deepEqual(live.events,["game"]);
});
test("A late window list cannot select the provisional Home card and cannot trap Back",()=>{
  const {events,onInput}=dashboardCommands(true,true);
  onInput("a",false);onInput("b",false);assert.deepEqual(events,["back"]);
  const busy=dashboardCommands(false,true,true);
  busy.onInput("b",false);assert.deepEqual(busy.events,[]);
});
