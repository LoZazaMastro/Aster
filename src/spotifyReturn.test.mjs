import {readFileSync} from "node:fs";
import {stripTypeScriptTypes} from "node:module";
import {test} from "node:test";
import assert from "node:assert/strict";
import {runInNewContext} from "node:vm";

const read = file=>readFileSync(new URL(file,import.meta.url),"utf8");
const player = read("./music.ts");
const connect = read("./spotifyConnect.ts");
const local = stripTypeScriptTypes(player.slice(player.indexOf("let trackHistory"),player.indexOf("export function seekMusic("))
  .replace(/^export /gm,"").replaceAll("import.meta.hot","false"));
const remote = stripTypeScriptTypes(connect.slice(connect.indexOf("let nativePreparation"),connect.indexOf("export const pairSpotifyConnect")));
const queue = ["a","b","c"].map(path=>({path}));
const settle = () => new Promise(resolve=>setImmediate(resolve));

function fixture(initial = {}, invoke = async()=>{}) {
  const state={ queue:[], index:-1, playing:false, volume:70, shuffle:false, repeat:"off", ...initial };
  const claims=[], listeners={};
  let external;
  const media={
    paused:true,ended:false,currentTime:0,
    addEventListener(name,fn){ (listeners[name]??=[]).push(fn); },
    fire(name){ for(const fn of listeners[name]??[]) fn(); },
    hasAttribute(){ return !!this.src; },
    getAttribute(){ return this.src; },
    get src(){ return this.currentSrc; },
    set src(value){ this.ended=false; this.currentSrc=value; this.fire("loadstart"); },
    async play(){ this.paused=this.ended=false; this.fire("play"); },
    pause(){ if(this.paused) return; this.paused=true; this.fire("pause"); },
    end(){ this.ended=true; this.pause(); this.fire("ended"); },
  };
  const api=runInNewContext(local+"\n({startTrack,skipTrack,toggleTrack,stopTrack,selectQueuedTrack,pauseLocalMusicForPreview})",{
    audio:media, isTauri:true, toSrc:path=>path, localStorage:{setItem(){}},
    getMusicEqualizer:()=>({enabled:false}),
    useMusic:{getState:()=>state,setState:v=>Object.assign(state,v)},
    listen:async(name,cb)=>{ assert.equal(name,"aster:external-music-playing"); external=cb; },
    invoke:name=>{ assert.equal(name,"music_local_started"); claims.push(state.index); return invoke(); },
  });
  return {api,media,state,claims,external:payload=>external({payload})};
}

for(const repeat of ["off","one","all"]) {
  test("automatic continuation keeps a single claim with repeat="+repeat,()=>{
    const {api,media,state,claims}=fixture({repeat});
    const index=repeat==="all"?2:0;
    api.startTrack(queue,index);
    media.fire("playing");
    media.end();
    assert.equal(state.index,repeat==="off"?1:0);
    media.fire("playing");
    media.fire("playing");
    assert.deepEqual(claims,[index]);
    api.toggleTrack();
    api.toggleTrack();
    media.fire("playing");
    assert.deepEqual(claims,[index,state.index]);
  });
}
test("first local file fails before playing, the next audible song must still claim the speakers",()=>{
  const {api,media,state,claims}=fixture();
  api.startTrack(queue,0);
  media.fire("error");
  assert.equal(state.index,1);
  media.fire("playing");
  assert.deepEqual(claims,[1]);
});
test("an unreadable automatic next file cannot interrupt a pending remote selection",()=>{
  const {api,media,state,claims}=fixture();
  api.startTrack(queue,0);
  media.fire("playing");
  media.end();
  media.fire("error");
  assert.equal(state.index,2);
  media.fire("playing");
  assert.deepEqual(claims,[0]);
});
test("manual previous, manual next and shuffle history are distinguished",()=>{
  const {api,media,state,claims}=fixture({shuffle:true});
  api.startTrack(queue,0);
  media.fire("playing");
  api.selectQueuedTrack(1);
  media.fire("playing");
  api.skipTrack(-1);
  media.fire("playing");
  media.end();
  assert.equal(state.index,1);
  media.fire("playing");
  assert.deepEqual(claims,[0,1,0]);
  api.skipTrack(1);
  media.fire("playing");
  assert.deepEqual(claims,[0,1,0,2]);
});
for(const provider of ["spotify","youtubeMusic"]) {
  test(provider+" wins even if local ended is already queued",()=>{
    const {api,media,state,claims,external}=fixture();
    api.startTrack(queue,0);
    media.fire("playing");
    media.ended=true;
    media.pause();
    external(provider);
    media.fire("ended");
    assert.equal(state.index,0);
    assert.equal(media.paused,true);
    api.toggleTrack();
    media.fire("playing");
    assert.deepEqual(claims,[0,0]);
  });
}
test("a Spotify handoff during a preview cancels its pending local resume",async()=>{
  const {api,media,external,claims}=fixture();
  api.startTrack(queue,0);
  media.fire("playing");
  const resume=api.pauseLocalMusicForPreview();
  external("spotify");
  await resume();
  assert.equal(media.paused,true);
  assert.deepEqual(claims,[0]);
});
test("a stopped local play promise cannot mark a successful handoff as an error",async()=>{
  const {api,media,state,external}=fixture();
  const opening=Promise.withResolvers();
  media.play=()=>opening.promise;
  api.startTrack(queue,0);
  external("spotify");
  opening.reject(new Error("Interrupted"));
  await settle();
  assert.equal(state.error,false);
});
test("a rejected claim allows the next track to claim",async()=>{
  const {api,media,claims}=fixture({},async()=>{throw new Error("Offline");});
  api.startTrack(queue,0);
  media.fire("playing");
  await settle();
  media.end();
  media.fire("playing");
  assert.deepEqual(claims,[0,1]);
});
test("late failure of a previous claim cannot revoke the current one",async()=>{
  const first=Promise.withResolvers();
  let count=0;
  const {api,media,claims}=fixture({},()=>count++===0?first.promise:Promise.resolve());
  api.startTrack(queue,0);
  media.fire("playing");
  api.selectQueuedTrack(1);
  media.fire("playing");
  first.reject(new Error("Late"));
  await settle();
  media.fire("playing");
  assert.deepEqual(claims,[0,1]);
});
test("manual replay after queue exhaustion claims the output again",()=>{
  const {api,media,claims}=fixture();
  api.startTrack(queue,2);
  media.fire("playing");
  media.end();
  assert.equal(media.paused,true);
  api.toggleTrack();
  media.fire("playing");
  assert.deepEqual(claims,[2,2]);
});

async function clock(status) {
  let elapsed=0,opens=0;
  const timers=new Map();
  const prepare=runInNewContext(remote+"\nprepareSpotifyPlayback",{
    isTauri:true, performance:{now:()=>elapsed}, observeMusicLink:(_,p)=>p,
    invoke:async command=>{if(command==="spotify_connect_prepare")opens++; return status(elapsed);},
    window:{
      setTimeout(fn,ms){timers.set(fn,elapsed+ms);return fn;},
      clearTimeout(fn){timers.delete(fn);},
    },
  });
  const pending=prepare();
  assert.equal(pending,prepare());
  await settle();
  while (timers.size) {
    const [fn,at]=[...timers].sort((a,b)=>a[1]-b[1])[0];
    timers.delete(fn);elapsed=at;
    assert.ok(elapsed<=56_200);
    fn();
    await settle();
  }
  const result=await pending;
  assert.equal(opens,1);
  return {result,elapsed};
}
test("missing prepare or status replies release the shared receiver wait",async()=>{
  for(const first of [true,false]){
    const timed=await clock(ms=>first||ms>0?new Promise(()=>{}):{state:"connecting"});
    assert.equal(timed.result,null);
    assert.equal(timed.elapsed,28_000);
  }
});
test("receiver starting slowly still gets the full registration window",async()=>{
  const timed=await clock(ms=>ms<52_600 ? {state:"connecting",registering:ms>=27_800} : {state:"connected"});
  assert.equal(timed.result.state,"connected");
  assert.equal(timed.elapsed,52_600);
});
test("a stalled phase and toggling registration never extend the wait indefinitely",async()=>{
  for(const registering of [true,false]) {
    const timed=await clock(()=>({state:"connecting",registering}));
    assert.equal(timed.elapsed,28_000);
  }
  const timed=await clock(ms=>({state:"connecting",registering:ms>=27_800 && ms%400!==0}));
  assert.equal(timed.elapsed,55_800);
});
test("terminal status stops the wait immediately",async()=>{
  const timed=await clock(ms=>ms<800 ? {state:"connecting"} : {state:"error",error:"premium-required"});
  assert.equal(timed.elapsed,800);
  assert.equal(timed.result.error,"premium-required");
});
