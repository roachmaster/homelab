pub(crate) const WORKER: &str = r#"'use strict';
// GENERATED reusable WASM/HTTP adapter. CONFIG is validated Rust declaration data.
const MAX=8*1024*1024;
const WORKSPACE_MAX=2*1024*1024;
const NAVIGATION_CACHE_MAX=256*1024;
const encoder=new TextEncoder();const decoder=new TextDecoder('utf-8',{fatal:true});
let wasm=null;let csrf=null;let closed=false;
const workspaceTab=typeof name==='string'&&/^[0-9a-f]{32}$/.test(name)?name:null;
const workspaceEndpoint=typeof CONFIG.workspace_checkpoint?.endpoint==='string'?CONFIG.workspace_checkpoint.endpoint:null;
let workspaceLease=null;
let workspaceRevision=0;
let workspaceJSON=null;
let latestCheckpoint=null;
let latestWorkspace=null;
let mailNavigation=null;
let agentsNavigationLocked=false;
let agentsNavigation=null;
let localCheckpointSequence=0;
const localCheckpointAcks=new Map();
let workspaceEpoch=null;
let navigationCache=null;
let pendingEntryAction=null;
let entryReceived=false;
let sessionRestored=false;
let pendingLocalCheckpoint=null;
let wasmStarted=false;
function applyEntryAction(){
  if(!sessionRestored||!pendingEntryAction)return;
  const {kind,fragment}=pendingEntryAction;pendingEntryAction=null;
  dispatch({kind});
  postMessage({kind:'entry_applied',fragment});
}
const pending=new Map();
const timers=new Map();
function valueAt(value,path){
  for(const part of path.split('.')){
    if(value===null||typeof value!=='object'||!Object.hasOwn(value,part))return undefined;
    value=value[part];
  }
  return value;
}
function field(value,path){
  const result=valueAt(value,path);
  if(typeof result!=='string'&&typeof result!=='number')throw new Error('Invalid declared field');
  return result;
}
function safeJson(text){let depth=0,quoted=false,escape=false;for(const c of text){if(quoted){if(escape)escape=false;else if(c==='\\')escape=true;else if(c==='"')quoted=false;}else if(c==='"')quoted=true;else if(c==='{'||c==='['){if(++depth>64)throw new Error('Nesting limit');}else if(c==='}'||c===']')depth--;}return JSON.parse(text);}
async function bounded(response,limit){const reader=response.body?.getReader();if(!reader)throw new Error('Missing response body');const chunks=[];let total=0;try{for(;;){const {value,done}=await reader.read();if(done)break;total+=value.length;if(total>limit){await reader.cancel();throw new Error('Byte limit');}chunks.push(value);}}finally{reader.releaseLock();}const bytes=new Uint8Array(total);let at=0;for(const c of chunks){bytes.set(c,at);at+=c.length;}return bytes;}
async function workspaceRequest(body,keepalive,signal){
  return fetch(workspaceEndpoint,{
    method:'POST',headers:{'Content-Type':'application/json','Forge-CSRF':csrf},
    body,keepalive,signal,credentials:'same-origin',redirect:'error',cache:'no-store'
  });
}
async function restoreWorkspace(){
  if(!workspaceEndpoint||!workspaceTab||!csrf)return {snapshot:null,unavailable:false};
  const controller=new AbortController();
  const timer=setTimeout(()=>controller.abort(),2500);
  try{
    const request={operation:'restore',tab:workspaceTab,...(CONFIG.preserve_workspace_chat?{preserve_chat:true}:{})};
    const response=await workspaceRequest(JSON.stringify(request),false,controller.signal);
    if(!response.ok){await response.body?.cancel();return {snapshot:null,unavailable:response.status>=500};}
    const saved=safeJson(decoder.decode(await bounded(response,WORKSPACE_MAX)));
    if(!/^[0-9a-f]{64}$/.test(saved.lease))return {snapshot:null,unavailable:false};
    workspaceLease=saved.lease;
    workspaceJSON=saved.snapshot?JSON.stringify(saved.snapshot):null;
    return {snapshot:saved.snapshot??null,unavailable:false};
  }catch(_){return {snapshot:null,unavailable:true};}finally{clearTimeout(timer);}
}
async function saveCheckpoint(checkpoint){
  const controller=new AbortController();
  const timer=setTimeout(()=>controller.abort(),5000);
  try{
    const {body,bytes}=checkpoint;
    let response;
    try{
      response=await workspaceRequest(body,bytes<=60*1024,controller.signal);
    }catch(error){
      if(bytes>60*1024||controller.signal.aborted)throw error;
      response=await workspaceRequest(body,false,controller.signal);
    }
    checkpoint.saved=response.ok;
    await response.body?.cancel();
  }catch(_){}finally{clearTimeout(timer);}
}
function checkpointWorkspace(snapshot){
  latestWorkspace=snapshot;
  if(!workspaceEndpoint||!workspaceLease||!csrf||!snapshot)return;
  const json=JSON.stringify(snapshot);
  if(json===workspaceJSON)return;
  const body=JSON.stringify({operation:'save',tab:workspaceTab,lease:workspaceLease,revision:++workspaceRevision,snapshot,...(CONFIG.preserve_workspace_chat?{preserve_chat:true}:{})});
  const bytes=encoder.encode(body).length;
  if(bytes>WORKSPACE_MAX)return;
  workspaceJSON=json;
  const checkpoint={body,bytes,saved:false,pending:null};
  checkpoint.pending=saveCheckpoint(checkpoint);
  latestCheckpoint=checkpoint;
}
async function flushWorkspace(notify){
  const checkpoint=latestCheckpoint;
  if(checkpoint){
    await checkpoint.pending;
    if(!checkpoint.saved&&checkpoint===latestCheckpoint){
      checkpoint.pending=saveCheckpoint(checkpoint);
      await checkpoint.pending;
    }
  }
  if(notify)postMessage({kind:'workspace_flushed'});
}
async function flushNavigation(id){
  if(!workspaceEndpoint){
    postMessage({kind:'workspace_navigation_flushed',id,saved:true,requires_cache:false,cache:null});
    return;
  }
  const snapshot=latestWorkspace;
  const json=JSON.stringify(snapshot);
  const checkpoint=latestCheckpoint;
  await flushWorkspace(false);
  // Only leave once the canonical checkpoint exactly matches this handoff.
  const saved=Boolean(workspaceLease&&snapshot&&workspaceJSON===json&&
    JSON.stringify(latestWorkspace)===json&&(!checkpoint||checkpoint.saved));
  let cache=null;
  if(saved&&workspaceEpoch&&!agentsNavigationLocked){
    cache=navigationCacheJSON(snapshot);
  }
  const requiresCache=Boolean(mailNavigation?.active||agentsNavigation);
  postMessage({kind:'workspace_navigation_flushed',id,saved:saved&&!agentsNavigationLocked&&(!requiresCache||cache!==null),requires_cache:requiresCache,cache});
}
function localNavigationCheckpoint(snapshot){
  if(!agentsNavigation||!workspaceEpoch||!workspaceTab)return null;
  const cache=navigationCacheJSON(snapshot);
  if(cache===null||localCheckpointAcks.size>=64)return {snapshot:agentsNavigation,pending:Promise.resolve(false)};
  const id=++localCheckpointSequence;
  const pending=new Promise(resolve=>{
    const timer=setTimeout(()=>{localCheckpointAcks.delete(id);resolve(false);},2500);
    localCheckpointAcks.set(id,{resolve,timer});
  });
  postMessage({kind:'navigation_checkpoint',id,cache});
  return {snapshot:agentsNavigation,pending};
}
function navigationCacheJSON(snapshot){
  const record={version:1,tab:workspaceTab,epoch:workspaceEpoch,snapshot:navigationSnapshot(snapshot),...(mailNavigation?{mail:mailNavigation}:{}),...(agentsNavigation?{agents:agentsNavigation}:{})};
  let cache=JSON.stringify(record);
  if(encoder.encode(cache).length>NAVIGATION_CACHE_MAX&&CONFIG.preserve_workspace_chat&&workspaceLease){
    // A successful restore established the durable copy. Retain exact local
    // request identity without duplicating an oversized immutable snapshot.
    // With no lease the local snapshot may be the only copy; never discard it.
    record.snapshot=null;cache=JSON.stringify(record);
  }
  return encoder.encode(cache).length<=NAVIGATION_CACHE_MAX?cache:null;
}
function navigationSnapshot(snapshot){
  // Keep draft text and selection hints. Rust validates the restored snapshot.
  const chat=snapshot?.chat;
  if(!Array.isArray(chat?.conversations)||chat.conversations.length>16)return null;
  if(CONFIG.preserve_workspace_chat)return snapshot;
  const conversations=chat.conversations.map(item=>({draft:typeof item?.draft==='string'?item.draft:'',messages:[]}));
  return {chat:{selected:chat.selected,model_id:chat.model_id,conversations},
    workbench:snapshot.workbench,workbench_open:snapshot.workbench_open};
}
function dispatch(event,presentation_sequence=null,suppressView=false){
  if(closed||!wasm)return;
  const input=encoder.encode(JSON.stringify({now_ms:Date.now(),event}));if(input.length>MAX)throw new Error('Input limit');
  const ptr=wasm.reserve_input(input.length);if(!ptr)throw new Error('Input allocation refused');
  new Uint8Array(wasm.memory.buffer,ptr,input.length).set(input);
  const status=wasm.dispatch_input();const len=wasm.output_len();const out=wasm.output_ptr();
  if(!status || !len || len>MAX || out+len>wasm.memory.buffer.byteLength)throw new Error('Invalid WASM result');
  let result;try{result=safeJson(decoder.decode(new Uint8Array(wasm.memory.buffer,out,len).slice()));}finally{wasm.release_output();}
  if(result.protocol_version!==1)throw new Error('Protocol mismatch');
  let localCheckpoint=null;
  if(!suppressView){
    mailNavigation=result.mail_navigation??null;
    agentsNavigation=result.agents_navigation??null;
    agentsNavigationLocked=result.agents_navigation_locked===true;
    postMessage({kind:'view',view:result.view,presentation_sequence,has_workspace_work:result.has_workspace_work});
    checkpointWorkspace(result.workspace);
    if(Object.hasOwn(result,'checkpoint'))postMessage({kind:'save_checkpoint',value:result.checkpoint===null?null:JSON.stringify(result.checkpoint)});
    localCheckpoint=localNavigationCheckpoint(result.workspace);
  }
  for(const effect of result.effects)run(effect,localCheckpoint).catch(()=>fatal('Invalid application effect. Reload to retry.'));
}
function fatal(message){
  if(closed)return;
  closed=true;
  for(const c of pending.values())c.abort();
  for(const timer of timers.values())clearTimeout(timer);
  pending.clear();
  timers.clear();
  for(const ack of localCheckpointAcks.values()){clearTimeout(ack.timer);ack.resolve(false);}
  localCheckpointAcks.clear();
  csrf=null;
  wasm=null;
  postMessage({kind:'fatal',message});
}
function failed(id,category){try{dispatch({kind:'network_failed',request_id:id,category});}catch(_){fatal('The worker could not accept a transport result. Reload to retry.');}}
async function run(effect,localCheckpoint=null){
  if(effect.kind==='abort'){const active=pending.get(effect.token.request_id);if(active)active.abort();return;}
  if(effect.kind==='navigate'){if(typeof effect.url==='string'&&/^https?:\/\//.test(effect.url))postMessage({kind:'navigate',url:effect.url});return;}
  const timerBinding=CONFIG.timers.find(timer=>timer.effect_kind===effect.kind);
  if(timerBinding){
    const argument=field(effect,timerBinding.argument_field);
    clearTimeout(timers.get(effect.kind));
    const timer=setTimeout(()=>{
      timers.delete(effect.kind);
      if(!closed)dispatch({kind:timerBinding.event_kind,[timerBinding.argument_field]:argument});
    },timerBinding.delay_ms);
    timers.set(effect.kind,timer);
    return;
  }
  const binding=CONFIG.bindings.find(b=>b.kind===effect.kind);if(!binding)throw new Error('Undeclared transport effect');
  const id=String(field(effect,binding.request_id));
  const {delay_ms,wait_for_slot_ms,expire_session_on_denial,expire_session_on_unauthenticated,local_checkpoint_path}=binding.policy;
  if(local_checkpoint_path&&(!localCheckpoint||JSON.stringify(valueAt(localCheckpoint.snapshot,local_checkpoint_path))!==JSON.stringify(effect)||!await localCheckpoint.pending)){
    failed(id,'unavailable');return;
  }
  if(delay_ms)await new Promise(resolve=>setTimeout(resolve,delay_ms));
  if(wait_for_slot_ms){
    // Wait for an initial slot. This does not replay a dispatched request.
    const slotDeadline=Date.now()+wait_for_slot_ms;
    while(!closed&&pending.size>=2&&Date.now()<slotDeadline)await new Promise(resolve=>setTimeout(resolve,100));
  }
  if(closed)return;
  if(pending.has(id)||pending.size>=2){failed(id,'limit');return;}
  let duration=binding.timeout_ms??5000;
  if(binding.deadline){duration=Math.min(duration,Number(field(effect,binding.deadline))-Date.now());if(duration<=0){failed(id,'timeout');return;}}
  const controller=new AbortController();pending.set(id,controller);let timedOut=false;
  const timer=setTimeout(()=>{timedOut=true;controller.abort();},duration);
  try{
    const headers={'Content-Type':'application/json'};
    for(const h of binding.headers)headers[h.name]=h.literal===null?String(field(effect,h.field)):h.literal;
    if(binding.csrf){if(!csrf){failed(id,'denied');return;}headers['Forge-CSRF']=csrf;}
    const body=JSON.stringify(effect);if(encoder.encode(body).length>16384)throw new Error('Request limit');
    const response=await fetch('/forge/v1/dispatch',{method:'POST',headers,body,credentials:'same-origin',redirect:'error',signal:controller.signal,cache:'no-store'});
    const typedErrors=binding.error_events??[];
    if(expire_session_on_denial&&(response.status===401||response.status===403)||expire_session_on_unauthenticated&&response.status===401){
      if(response.body)await response.body.cancel();
      fatal('Your Forge session expired. Reload to reconnect.');return;
    }
    if(!response.ok&&(!typedErrors.length||!(response.status>=400&&response.status<500||response.status===503))){
      if(response.body)await response.body.cancel();
      failed(id,response.status===401||response.status===403?'denied':response.status===413?'limit':response.status===408||response.status===504?'timeout':response.status>=500?'unavailable':'invalid_response');return;
    }
    const bytes=await bounded(response,response.ok?MAX:16384);const decoded=safeJson(decoder.decode(bytes));
    if(binding.deadline && Date.now()>Number(field(effect,binding.deadline))){failed(id,'timeout');return;}
    const events=response.ok?binding.accept_events:typedErrors;
    const bare=binding.policy.bare_reply===true;
    const event=bare?decoded:decoded.event;
    if((!bare&&decoded.protocol_version!==1)||!event||!events.includes(event.kind)||((!response.ok||bare)&&event.request_id!==id))throw new Error('Unexpected response envelope');
    let saved=null;
    let savedMail=null;
    let savedAgents=null;
    const acceptedSession=decoded.csrf!=null;
    if(acceptedSession){
      if(typeof decoded.csrf!=='string'||!/^[-a-zA-Z0-9_]{16,128}$/.test(decoded.csrf))throw new Error('Invalid session metadata');
      csrf=decoded.csrf;
    }
    if(acceptedSession&&workspaceEndpoint){
      workspaceEpoch=decoded.event.catalog?.session_epoch??null;
      const restore=await restoreWorkspace();
      const cache=navigationCache;
      navigationCache=null;
      const matchesCache=cache?.version===1&&cache.tab===workspaceTab&&workspaceEpoch&&cache.epoch===workspaceEpoch;
      if(matchesCache)savedMail=cache.mail??null;
      if(matchesCache&&(decoded.event.catalog?.work_enabled===true||decoded.event.catalog?.usage_enabled===true))savedAgents=cache.agents??null;
      if(restore.unavailable&&matchesCache){
        saved=navigationSnapshot(cache.snapshot);
      }else{
        saved=restore.snapshot;
        postMessage({kind:'clear_navigation_cache'});
      }
    }
    try{
      // The completed request should not occupy a slot used by its effects.
      pending.delete(id);
      dispatch(event,null,saved!==null||savedMail!==null||savedAgents!==null);
      if(saved!==null)dispatch({kind:'restore_workspace',snapshot:saved});
      if(savedMail!==null)dispatch({kind:'restore_mail_navigation',snapshot:savedMail});
      if(savedAgents!==null)dispatch({kind:'restore_agents_navigation',snapshot:savedAgents});
      if(acceptedSession){sessionRestored=true;applyEntryAction();}
    }catch(_){fatal('Invalid application ABI result. Reload to retry.');}
  }catch(e){failed(id,timedOut?'timeout':controller.signal.aborted?'cancelled':e instanceof TypeError?'unavailable':'invalid_response');}
  finally{clearTimeout(timer);pending.delete(id);}
}
const ready=(async()=>{
  const wasmUrl=typeof WASM_PATH==='string'?WASM_PATH:'/app.wasm';
  const response=await fetch(wasmUrl,{credentials:'same-origin',cache:'no-store'});if(!response.ok)throw new Error('WASM asset unavailable');
  const bytes=await bounded(response,MAX);const instance=await WebAssembly.instantiate(bytes,{});wasm=instance.instance.exports;
  for(const name of ['abi_version','reserve_input','dispatch_input','output_ptr','output_len','release_output'])if(typeof wasm[name]!=='function')throw new Error('Missing WASM export');
  if(wasm.abi_version()!==19 || !(wasm.memory instanceof WebAssembly.Memory))throw new Error('WASM ABI mismatch');
  wasmStarted=true;
  if(pendingLocalCheckpoint!==null){const saved=pendingLocalCheckpoint;pendingLocalCheckpoint=null;dispatch({kind:'restore_checkpoint',checkpoint:saved},null,true);}
  dispatch({kind:CONFIG.initial_event});
})();
ready.catch(()=>fatal('Could not start the verified Rust WASM application. Reload to retry.'));
onmessage=async({data})=>{if(closed)return;try{
  if(data&&typeof data==='object'&&Object.hasOwn(data,'navigation_checkpoint_saved')){
    const value=data.navigation_checkpoint_saved;
    if(value&&Number.isSafeInteger(value.id)&&typeof value.saved==='boolean'){
      const ack=localCheckpointAcks.get(value.id);
      if(ack){localCheckpointAcks.delete(value.id);clearTimeout(ack.timer);ack.resolve(value.saved);}
    }
    return;
  }
  if(typeof data?.workspace_navigation_cache==='string'){
    if(!workspaceEndpoint)return;
    const text=data.workspace_navigation_cache;
    if(text.length<=NAVIGATION_CACHE_MAX&&encoder.encode(text).length<=NAVIGATION_CACHE_MAX){
      try{navigationCache=safeJson(text);}catch(_){}
    }
    return;
  }
  if(typeof data?.local_checkpoint==='string'){
    if(data.local_checkpoint.length<=65536){
      try{
        const parsed=safeJson(data.local_checkpoint);
        if(wasmStarted)dispatch({kind:'restore_checkpoint',checkpoint:parsed});
        else pendingLocalCheckpoint=parsed;
      }catch(_){}
    }
    return;
  }
  if(typeof data?.entry_fragment==='string'){
    if(!entryReceived){
      entryReceived=true;
      const fragment=data.entry_fragment;
      if(fragment.length<=64&&Object.hasOwn(CONFIG.entry_actions,fragment))pendingEntryAction={kind:CONFIG.entry_actions[fragment],fragment};
      await ready;
      applyEntryAction();
    }
    return;
  }
  await ready;
  if(data?.flush_workspace==='reload'||data?.flush_workspace==='background')await flushWorkspace(data.flush_workspace==='reload');
  else if(data?.flush_workspace==='navigation'&&Number.isSafeInteger(data.id))await flushNavigation(data.id);
  else if(data&&typeof data==='object'&&Object.hasOwn(data,'presentation_sequence')){
    if(Object.keys(data).length!==2||!Object.hasOwn(data,'event')||!Number.isSafeInteger(data.presentation_sequence)||data.presentation_sequence<1||data.presentation_sequence>2147483647)throw new Error('Invalid presentation envelope');
    dispatch(data.event,data.presentation_sequence);
  }else dispatch(data);
}catch(_){fatal('The worker rejected this application message. Reload to retry.');}};
"#;
