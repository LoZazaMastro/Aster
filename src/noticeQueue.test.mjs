import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { NoticeClocks, noticesThatFit } from './noticeQueue.ts';
const read = file=>readFileSync(new URL(file,import.meta.url),'utf8');
const notifications=stripTypeScriptTypes(read('./notifications.ts').replace(/^import [^;]+;/gm,'')
  .replace(/^export /gm,'').replace(/import\.meta\.glob[^;]+;/,'{};'));
function store(reduced=false) {
  function create(init) {
    let state=init();
    return {getState:()=>state,setState:update=>{ state={...state,...(typeof update==='function'?update(state):update)}; }};
  }
  const api=Function('create','NoticeClocks','globalThis','t',notifications+'\nreturn {notify,notifyVolume,setDiscordNoticeAccount,setNotificationPreference,useNotifications,noticeClocks,removeNotification};')
    (create,NoticeClocks,{matchMedia:()=>({matches:reduced})},v=>v);
  const state=api.useNotifications.getState;
  const sync=(entries=state().banners)=>api.noticeClocks.sync(state().banners,new Set(entries.map(row=>row.id)));
  return {...api,state,sync};
}
const row=(id,extra={})=>({id,height:100,edge:4,waiting:true,priority:false,leaving:false,...extra});
test('existing rows retain their slots, an interactive notice takes the next free slot, animated exits count',()=>{
  const a=row('a',{waiting:false}), b=row('b',{waiting:false});
  const waiting=[row('c'),row('update',{priority:true})];
  assert.deepEqual([...noticesThatFit([a,b,...waiting],200,false)],['a','b']);
  assert.deepEqual([...noticesThatFit([{...a,leaving:true},b,...waiting],200,false)],['b']);
  assert.deepEqual([...noticesThatFit([b,...waiting],200,false)],['b','update']);
  assert.deepEqual([...noticesThatFit([b,...waiting],100,true)],['b']);
  assert.deepEqual([...noticesThatFit([b,...waiting],0,true)],[]);
  assert.deepEqual([...noticesThatFit([row('large')],80,false)],['large']);
});
test('call priority preserves the interactive control and oldest passive, then restores arrival order',()=>{
  const all=['a','b','c','update'].map(id=>row(id,{priority:id==='update',waiting:false}));
  assert.deepEqual(new Set(noticesThatFit(all,200,true)),new Set(['a','update']));
  assert.deepEqual([...noticesThatFit(all,400,false)],['a','b','c','update']);
  const swapping=[{...all[1],leaving:true},row('b'),row('c')];
  assert.deepEqual([...noticesThatFit(swapping,250,true)],['c']);
});
test('a clock starts on admission, restarts in full after interruption, relays and finishes once',t=>{
  t.mock.timers.enable({apis:['setTimeout']});
  let starts=0,ends=0,completed=0;
  const clocks=new NoticeClocks();
  clocks.put('x',5440,()=>ends++,()=>starts++,()=>completed++);
  const sync=show=>clocks.sync([{id:'x'}],new Set(show?['x']:[]));
  sync(false); t.mock.timers.tick(10000); assert.equal(starts,0);
  sync(true); t.mock.timers.tick(5000); sync(false); t.mock.timers.tick(10000);
  assert.equal(ends,0); sync(true); t.mock.timers.tick(5439); assert.equal(ends,0);
  t.mock.timers.tick(1); assert.deepEqual([starts,ends,completed],[1,1,1]);
  clocks.put('x',5,()=>ends++); sync(true); clocks.clear(); t.mock.timers.tick(10); assert.equal(ends,1);
});
test('six Discord notices plus two queued stay for 5440 ms each, one kept waiting 10 s is dropped, logout clears hidden content',t=>{
  t.mock.timers.enable({apis:['setTimeout']});
  const {notify,state,sync,setDiscordNoticeAccount}=store();
  setDiscordNoticeAccount('1000000000000000');
  for(let i=0;i<8;i++)notify('item'+i,'info','discord',false,{silent:true});
  assert.equal(state().banners.length,8);
  sync(state().banners.slice(0,6));
  t.mock.timers.tick(5439);assert.equal(state().banners.length,8);
  t.mock.timers.tick(1);assert.equal(state().banners.length,2);
  sync([]);t.mock.timers.tick(560);assert.equal(state().banners.length,2);
  sync(state().banners.slice(0,1));t.mock.timers.tick(3999);assert.equal(state().banners.length,2);
  t.mock.timers.tick(1);assert.deepEqual(state().banners.map(b=>b.text),['item6']);
  t.mock.timers.tick(1440);assert.equal(state().banners.length,0);
  assert.equal(state().history.length,8);
  setDiscordNoticeAccount(undefined);sync();assert.equal(state().banners.length,0);assert.equal(state().history.length,0);
});
test('volume and controller updates replace in place and restart only their own duration',t=>{
  t.mock.timers.enable({apis:['setTimeout']});
  const {notify,notifyVolume,state,sync}=store();
  const controller=label=>notify(label,'info','system',false,{controller:{padId:2},duration:3000,silent:true});
  controller('first');notifyVolume(1,false);sync();t.mock.timers.tick(1700);
  controller('updated');notifyVolume(27,false);sync();
  assert.deepEqual(state().banners.map(b=>b.id),['controller-2','volume']);
  assert.equal(state().banners[1].media.volume.level,27);
  t.mock.timers.tick(2299);assert.equal(state().banners.length,2);
  t.mock.timers.tick(1);assert.equal(state().banners.length,1);
  t.mock.timers.tick(140);assert.equal(state().banners.length,0);
});
for (const reduced of [false,true]) test('unlock queue awaits its own entrance, reading and exit, reduced motion '+reduced,t=>{
  t.mock.timers.enable({apis:['setTimeout']});
  const {notify,state,sync}=store(reduced);
  for (const id of ['one','two']) notify(id,'good','achievements',false,{eventId:id,silent:true});
  assert.equal(state().history.length,2);sync([]);t.mock.timers.tick(20000);
  assert.deepEqual(state().banners.map(b=>b.text),['one']);
  sync();t.mock.timers.tick((reduced?6000:7400)-1);assert.equal(state().banners[0].text,'one');
  t.mock.timers.tick(1);
  if(!reduced){t.mock.timers.tick(559);assert.equal(state().banners.length,0);t.mock.timers.tick(1);}
  else t.mock.timers.tick(0);
  assert.deepEqual(state().banners.map(b=>b.text),['two']);
});
