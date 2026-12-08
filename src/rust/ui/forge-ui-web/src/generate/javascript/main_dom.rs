pub(super) const PART: &str = r#"'use strict';
// GENERATED reusable DOM/pane primitives. All semantic state is worker WASM-owned.
let worker=null;
let fatalState=false;
let actionByElement=new WeakMap();
let focusKeyByElement=new WeakMap();
let inputDrafts=new WeakMap();
let sourceViews=new WeakMap();
let transcriptViews=new WeakMap();
let listDetailViews=new WeakMap();
let presentationSequence=0;
let pendingActionOrigin=null;
let workspaceWork=false;
let documentDirty=false;
const activeEditor=document.querySelector('[data-active-editor]');
let leaveWarning=false;
let leaving=false;
let finishReload=null;
let navigation=null;
let navigationId=0;
const NAVIGATION_CACHE_KEY=document.documentElement.dataset.workspaceNavigationCache==='1'?'forge-workspace-navigation':null;
const CHECKPOINT_KEY=document.documentElement.dataset.checkpointKey||null;
const initialText=new Map([...document.querySelectorAll('[data-bind-text]')].map(n=>[n,n.textContent]));
const draftFields=[...document.querySelectorAll('textarea[data-action],[data-workspace-draft]')].filter(n=>n!==activeEditor);
const leaveDialog=document.querySelector('[data-leave-dialog]');
const dialogs=new Map([...document.querySelectorAll('[data-modal]')].map(n=>[n.id,n]));
const sheets=new Map([...document.querySelectorAll('[data-sheet]')].map(n=>[n.id,n]));
const sheetOpeners=new WeakMap();
const panelToggles=new Map([...document.querySelectorAll('button[data-action][aria-expanded][aria-controls]')].map(n=>[n.getAttribute('aria-controls'),n]));
const layouts=new Map();
const sourceFormats=new Map();
let typeahead=new WeakMap();
function element(id){return typeof id==='string'?document.getElementById(id):null;}
function updateSourceOverflow(source){
  const frame=source.closest('[data-source-frame]');
  if(!frame)return;
  frame.toggleAttribute('data-overflow-right',source.dataset.wrap!=='true'&&source.scrollWidth-source.clientWidth-source.scrollLeft>1);
}
function tabKey(){
  if(!NAVIGATION_CACHE_KEY)return '';
  try{
    const key='forge-workspace-tab';
    const saved=sessionStorage.getItem(key);
    if(saved&&/^[0-9a-f]{32}$/.test(saved))return saved;
    const tab=Array.from(crypto.getRandomValues(new Uint8Array(16)),b=>b.toString(16).padStart(2,'0')).join('');
    sessionStorage.setItem(key,tab);
    return tab;
  }catch(_){return '';}
}
function warnBeforeUnload(event){event.preventDefault();event.returnValue=true;}
function hasWork(){return workspaceWork||documentDirty||Boolean(inputDrafts.get(activeEditor))||draftFields.some(n=>n.value.trim().length>0);}
function syncLeaveWarning(){
  const enabled=!leaving&&hasWork();
  if(enabled===leaveWarning)return;
  leaveWarning=enabled;
  if(enabled)window.addEventListener('beforeunload',warnBeforeUnload);
  else window.removeEventListener('beforeunload',warnBeforeUnload);
}
function reloadPage(){
  if(leaving)return;
  leaving=true;
  syncLeaveWarning();
  if(!worker){location.reload();return;}
  const timer=setTimeout(()=>finishReload?.(),1250);
  finishReload=()=>{clearTimeout(timer);finishReload=null;location.reload();};
  worker.postMessage({flush_workspace:'reload'});
}
function readNavigationCache(){
  if(!NAVIGATION_CACHE_KEY)return null;
  try{return sessionStorage.getItem(NAVIGATION_CACHE_KEY);}catch(_){return null;}
}
function writeNavigationCache(cache){
  if(!NAVIGATION_CACHE_KEY)return cache==null;
  try{
    if(typeof cache==='string')sessionStorage.setItem(NAVIGATION_CACHE_KEY,cache);
    else sessionStorage.removeItem(NAVIGATION_CACHE_KEY);
    return true;
  }catch(_){return false;}
}
function readLocalCheckpoint(){
  if(!CHECKPOINT_KEY)return null;
  try{return sessionStorage.getItem(CHECKPOINT_KEY);}catch(_){return null;}
}
function writeLocalCheckpoint(value){
  if(!CHECKPOINT_KEY)return;
  try{
    if(typeof value==='string')sessionStorage.setItem(CHECKPOINT_KEY,value);
    else sessionStorage.removeItem(CHECKPOINT_KEY);
  }catch(_){}
}
function navigationStatus(message){
  const status=document.querySelector('[data-workspace-navigation-status]');
  if(status){status.textContent=message;status.hidden=!message;}
}
function finishNavigation(result){
  if(!navigation||result.id!==navigation.id)return;
  const {url,sequence,timer}=navigation;
  clearTimeout(timer);navigation=null;
  if(!result.saved||sequence!==presentationSequence||draftFields.some(n=>inputDrafts.get(n)?.invalid)){
    navigationStatus('Your latest workspace changes are still open here. Try opening the page again.');
    return;
  }
  const cached=writeNavigationCache(result.cache);
  if(result.requires_cache&&!cached){navigationStatus('Local recovery storage is unavailable. Keep this page open to preserve your draft.');return;}
  leaving=true;syncLeaveWarning();location.assign(url);
}
for(const link of document.querySelectorAll('a[data-workspace-navigation]'))link.addEventListener('click',event=>{
  if(event.defaultPrevented||event.button!==0||event.ctrlKey||event.metaKey||event.shiftKey||event.altKey)return;
  const url=new URL(link.href);
  if(url.origin!==location.origin)return;
  event.preventDefault();
  if(leaving||navigation)return;
  if(documentDirty||inputDrafts.get(activeEditor)){
    navigationStatus('Save or discard your file draft before leaving the workspace.');return;
  }
  if(draftFields.some(n=>inputDrafts.get(n)?.invalid)){
    navigationStatus('Shorten the draft to the message limit before leaving the workspace.');return;
  }
  if(!hasWork()){
    leaving=true;syncLeaveWarning();location.assign(url.href);return;
  }
  if(!worker){navigationStatus('Your workspace is unavailable. Reload and try opening the page again.');return;}
  const id=++navigationId;
  navigation={id,url:url.href,sequence:presentationSequence,timer:setTimeout(()=>finishNavigation({id,saved:false}),11000)};
  navigationStatus('Saving workspace…');
  worker.postMessage({flush_workspace:'navigation',id});
});
function visible(n){
  if(!n||!n.isConnected||n.closest('[hidden]'))return false;
  for(let p=n.parentElement;p;p=p.parentElement){
    if(p.tagName==='DIALOG'&&!p.open)return false;
    if(p.tagName==='DETAILS'&&!p.open&&!p.querySelector(':scope > summary')?.contains(n))return false;
  }
  return n.getClientRects?.().length!==0;
}
function listDetailState(tree){
  if(!tree?.dataset?.listDetail)return null;
  let state=listDetailViews.get(tree);
  if(state)return state;
  const detail=element(tree.dataset.listDetail),heading=element(tree.dataset.detailFocus),owner=element(tree.dataset.listScroll);
  if(!detail||!heading||!owner||!owner.contains(tree)||!owner.contains(detail)||!detail.contains(heading))return null;
  state={tree,detail,heading,owner,context:null,memory:null};listDetailViews.set(tree,state);return state;
}
function rememberListPosition(state,focus){
  const rows=[...state.tree.querySelectorAll('.fg-row-select')];
  const focused=rows.find(row=>row===focus)||rows.find(row=>row.tabIndex===0)||rows[0];
  const top=state.owner.getBoundingClientRect().top+state.owner.clientTop;
  const bottom=top+state.owner.clientHeight;
  const anchor=rows.find(row=>{const box=row.getBoundingClientRect();return box.bottom>top&&box.top<bottom;});
  return {focus:focusKeyByElement.get(focused),anchor:focusKeyByElement.get(anchor),offset:anchor?anchor.getBoundingClientRect().top-top:0,top:state.owner.scrollTop,left:state.owner.scrollLeft};
}
function captureListNavigation(bindings,focus){
  const frames=[];
  for(const binding of bindings){
    const state=listDetailState(element(binding.id));if(!state)continue;
    // The token is opaque accepted Rust context. It is never persisted in DOM,
    // URLs or storage, and the browser never derives application scope from it.
    const context=typeof binding.context==='string'?binding.context:null;
    const same=context!==null&&state.context===context;
    if(!same)state.memory=null;
    state.context=context;
    const list=visible(state.tree),detail=visible(state.detail);
    const position=same&&list?rememberListPosition(state,focus):null;
    if(position)state.memory=position;
    frames.push({state,list,detail,same,position,focused:state.tree.contains(focus)});
  }
  return frames;
}
function restoreListPosition(state,position){
  if(!position)return;
  state.owner.scrollTop=position.top;state.owner.scrollLeft=position.left;
  const anchor=[...state.tree.querySelectorAll('.fg-row-select')].find(row=>focusKeyByElement.get(row)===position.anchor);
  if(anchor){
    const top=state.owner.getBoundingClientRect().top+state.owner.clientTop;
    state.owner.scrollTop+=anchor.getBoundingClientRect().top-top-position.offset;
  }
}
function listReturnTarget(state,position){
  const rows=[...state.tree.querySelectorAll('.fg-row-select')];
  const top=state.owner.getBoundingClientRect().top+state.owner.clientTop;
  const bottom=top+state.owner.clientHeight;
  const inView=row=>{const box=row.getBoundingClientRect();return box.bottom>top&&box.top<bottom;};
  const retained=rows.find(row=>focusKeyByElement.get(row)===position?.focus);
  const anchor=rows.find(row=>focusKeyByElement.get(row)===position?.anchor&&inView(row));
  const target=retained||anchor||rows.find(row=>row.getAttribute('aria-selected')==='true')||rows.find(inView)||rows[0]||state.tree;
  for(const row of rows)row.tabIndex=row===target?0:-1;
  if(!rows.length)state.tree.tabIndex=0;
  // A removed row must not leave keyboard focus on an offscreen replacement.
  // The original retained row keeps its saved viewport without an extra reveal.
  if(!retained){
    const box=target.getBoundingClientRect();
    if(box.top<top)state.owner.scrollTop+=box.top-top;
    else if(box.bottom>bottom)state.owner.scrollTop+=box.bottom-bottom;
  }
  return target;
}
function finishListNavigation(frames,focus,origin,acknowledgedSequence){
  let target=null;
  const accepted=origin&&origin.sequence===acknowledgedSequence;
  for(const frame of frames){
    const {state}=frame;const list=visible(state.tree),detail=visible(state.detail);
    if(frame.same&&frame.list&&list){
      restoreListPosition(state,frame.position);
      if(frame.focused&&(!state.tree.contains(focus)||!visible(focus)))target=listReturnTarget(state,frame.position);
    }
    if(!frame.same||!accepted||!state.owner.contains(origin.node))continue;
    // Only an acknowledged local navigation that still owns focus may move it.
    // A delayed view cannot consume a newer action or interrupt another control.
    const ownsFocus=origin.node===focus;
    if(frame.list&&!list&&detail&&state.tree.contains(origin.node)&&ownsFocus){
      state.owner.scrollTop=0;state.owner.scrollLeft=0;target=state.heading;
    }else if(frame.detail&&!detail&&list&&ownsFocus){
      restoreListPosition(state,state.memory);
      target=listReturnTarget(state,state.memory);
    }
  }
  return target;
}
function openSheet(sheet,trigger){
  if(!sheet?.hasAttribute('data-sheet')||sheet.closest('[hidden]'))return;
  for(const other of sheets.values())if(other!==sheet&&other.open)other.close();
  sheetOpeners.set(sheet,trigger||document.activeElement);
  if(!sheet.open)sheet.showModal();
  for(const n of document.querySelectorAll('[data-sheet-open]'))n.setAttribute('aria-expanded',String(n.dataset.sheetOpen===sheet.id));
  const target=element(sheet.dataset.initialFocus);
  if(visible(target)&&!target.disabled)target.focus();
  else sheet.querySelector('[data-sheet-close]')?.focus();
}
function tell(event,sequence){if(worker && !fatalState)worker.postMessage(sequence===undefined?event:{event,presentation_sequence:sequence});}
function sendAction(n,value,sequence){
  if(!visible(n)||n.disabled)return;
  const bound=actionByElement.get(n);
  let action=bound || (n.hasAttribute('data-dynamic-action')?null:{kind:n.dataset.action});
  if(!action?.kind||!worker||fatalState)return;
  if(sequence===undefined){
    if(presentationSequence>=2147483647){fatal('The presentation message limit was reached. Reload to retry.');return;}
    sequence=++presentationSequence;
  }
  const pane=n.closest('[data-pane]');
  const uuidField=n.dataset.uuidField;
  if(uuidField){
    const bytes=crypto.getRandomValues(new Uint8Array(16));
    bytes[6]=(bytes[6]&15)|64;bytes[8]=(bytes[8]&63)|128;
    const hex=Array.from(bytes,b=>b.toString(16).padStart(2,'0')).join('');
    action={...action,[uuidField]:[hex.slice(0,8),hex.slice(8,12),hex.slice(12,16),hex.slice(16,20),hex.slice(20)].join('-')};
  }
  if(!navigation)navigationStatus('');
  tell(value===undefined?action:{...action,value},sequence);
  pendingActionOrigin={sequence,pane,node:n};
}
function setMarkdown(node,html){
  // Only sanitized HTML produced by the Rust Markdown renderer may pass here.
  node.innerHTML=html;
}
function showSourceFormat(format){
  const display=format.showDisplay&&format.html!==null;
  format.raw.hidden=display;
  format.preview.hidden=!display;
  format.rawButton.setAttribute('aria-pressed',String(!display));
  format.displayButton.setAttribute('aria-pressed',String(display));
  if(display&&format.rendered!==format.html){
    if(format.html==='')format.preview.textContent=format.preview.dataset.sourcePreviewEmpty??'';
    else setMarkdown(format.preview,format.html);
    format.rendered=format.html;
    format.preview.scrollTop=0;
  }
}
function updateSourceFormat(format,context,markdown){
  const html=typeof markdown?.rendered_html==='string'&&markdown.rendered_html.length<=131072
    ?markdown.rendered_html:null;
  if(context!==format.context||(format.html!==null&&html===null)){
    format.context=context;
    format.showDisplay=false;
    format.rendered=null;
    format.preview.replaceChildren();
  }
  format.html=html;
  format.controls.hidden=!markdown;
  format.displayButton.disabled=html===null;
  format.unavailable.hidden=!markdown||html!==null;
  showSourceFormat(format);
}
let metricViews=new WeakMap();
let flowDiagramViews=new WeakMap();
const SVG_NS='http://www.w3.org/2000/svg';
const FLOW_STATES=['completed','current','upcoming','skipped','warning','error','cancelled'];
const FLOW_MARKERS={completed:'✓',current:'●',upcoming:'○',skipped:'◌',warning:'!',error:'×',cancelled:'×'};
function clearProtected(){
  // Synchronous: never leave catalog/report pixels behind on pagehide or bfcache restore.
  for(const n of document.querySelectorAll('[data-protected]'))n.hidden=true;
  for(const n of document.querySelectorAll('.fg-screen:not([data-protected])'))n.hidden=false;
  for(const [n,text] of initialText){n.textContent=text;delete n.dataset.tone;}
  for(const n of document.querySelectorAll('select[data-action]')){n.replaceChildren();n.value='';n.removeAttribute('title');delete n.dataset.options;n.disabled=true;}
  for(const n of document.querySelectorAll('input,textarea')){n.value='';if(n.type==='checkbox')n.checked=false;n.setCustomValidity('');n.removeAttribute('aria-invalid');if(n.hasAttribute('data-action'))n.disabled=true;}
  for(const n of document.querySelectorAll('button[data-action],form[data-action] button'))n.disabled=true;
  for(const n of document.querySelectorAll('.fg-tree,.fg-details,.fg-metric-cards,.fg-timeline,.fg-flow-diagram,[data-source-view],[data-transcript]')){n.replaceChildren();n.scrollTop=0;delete n.dataset.conversation;}
  for(const n of document.querySelectorAll('[data-source-wrap],[data-compact-toolbar]')){
    if(n.hasAttribute('data-source-wrap')){
      const source=element(n.getAttribute('aria-controls'));
      if(source){delete source.dataset.wrap;updateSourceOverflow(source);}
      n.setAttribute('aria-pressed','false');
    }else n.setAttribute('aria-expanded','false');
  }
  for(const format of sourceFormats.values())updateSourceFormat(format,null,null);
  for(const n of document.querySelectorAll('[data-name-for]'))n.textContent='';
  for(const n of document.querySelectorAll('.fg-pane-body'))n.scrollTop=0;
  for(const n of document.querySelectorAll('.fg-disclosure'))n.open=false;
  for(const n of [...dialogs.values(),...sheets.values()])if(n.open)n.close();
  for(const n of [...panelToggles.values(),...document.querySelectorAll('[data-sheet-open]')])n.setAttribute('aria-expanded','false');
  actionByElement=new WeakMap();focusKeyByElement=new WeakMap();typeahead=new WeakMap();inputDrafts=new WeakMap();sourceViews=new WeakMap();transcriptViews=new WeakMap();presentationSequence=0;pendingActionOrigin=null;
  listDetailViews=new WeakMap();
  for(const state of layouts.values()){state.focus.clear();state.context.clear();state.reveal.clear();state.resetScroll.clear();}
  metricViews=new WeakMap();
  flowDiagramViews=new WeakMap();
  workspaceWork=false;
  documentDirty=false;
  syncLeaveWarning();
}
function stop(){const old=worker;worker=null;if(old)old.terminate();clearProtected();}
function fatal(message){
  if(fatalState)return;
  const priorWork=hasWork();
  fatalState=true;stop();
  workspaceWork=priorWork;syncLeaveWarning();
  document.querySelector('.fg-app').hidden=true;
  element('runtime-message').textContent=typeof message==='string'?message.slice(0,512):'Application stopped. Reload to retry.';
  element('runtime-recovery').hidden=false;
  element('runtime-reload').focus();
}
function focusRow(row){
  if(!row||!visible(row))return;
  const tree=row.closest('[role="tree"]');
  for(const n of tree.querySelectorAll('.fg-row-select'))n.tabIndex=n===row?0:-1;
  // Explicit keyboard tree navigation is newer user intent; automatic pane
  // restoration never passes here. Retain the pending dispatch's acknowledgement.
  if(pendingActionOrigin)pendingActionOrigin={...pendingActionOrigin,pane:row.closest('[data-pane]')};
  row.focus();row.scrollIntoView({block:'nearest'});
}
function paintBadge(node,value){
  node.classList.add('fg-badge');node.textContent=value.label;
  node.dataset.tone=['neutral','success','accent','warning','error'].includes(value.tone)?value.tone:'neutral';
}
function paintTime(node,value){
  node.textContent=value.label;
  if(value.exact){node.dateTime=value.exact;node.title=value.exact;}
  else{node.removeAttribute('datetime');node.removeAttribute('title');}
}
function renderMetricCards(binding){
  const host=element(binding.id);if(!host)return;
  const prior=new Map([...host.children].filter(n=>n.dataset.cardId).map(n=>[n.dataset.cardId,n]));
  const keep=new Set();let index=0;
  for(const card of binding.cards){
    keep.add(card.id);let node=prior.get(card.id),parts=node&&metricViews.get(node);
    if(!parts){
      node=document.createElement('article');node.className='fg-metric-card';node.dataset.cardId=card.id;node.setAttribute('role','listitem');
      const header=document.createElement('div');header.className='fg-metric-header';
      const select=document.createElement('button');select.type='button';select.className='fg-metric-select';
      const state=document.createElement('span');
      const refresh=document.createElement('button');refresh.type='button';refresh.className='fg-metric-refresh';refresh.textContent='↻';
      header.append(select,state,refresh);
      const slug=document.createElement('code');slug.className='fg-metric-slug';
      const quotas=document.createElement('div');quotas.className='fg-metric-quotas';
      const scope=document.createElement('p');scope.className='fg-metric-scope';
      const metrics=document.createElement('dl');metrics.className='fg-metric-grid';
      const observation=document.createElement('div');observation.className='fg-metric-observation';
      const freshness=document.createElement('span');const observed=document.createElement('time');observed.className='fg-metric-time';observation.append(freshness,observed);
      const details=document.createElement('details');details.className='fg-metric-details';
      const summary=document.createElement('summary');summary.textContent=card.details_label;
      const properties=document.createElement('dl');properties.className='fg-metric-properties';details.append(summary,properties);
      node.append(header,slug,quotas,scope,metrics,observation,details);
      select.addEventListener('click',()=>sendAction(select));refresh.addEventListener('click',()=>sendAction(refresh));
      parts={select,state,refresh,quotas,scope,metrics,freshness,observed,details,summary,properties,metricSignature:null,quotaSignature:null,detailSignature:null};metricViews.set(node,parts);
    }
    node.dataset.selected=String(card.selected);parts.summary.textContent=card.details_label;parts.select.textContent=card.title;parts.select.title=card.title;
    parts.select.setAttribute('aria-pressed',String(card.selected));parts.select.setAttribute('aria-label',card.select_label);
    actionByElement.set(parts.select,card.select);actionByElement.set(parts.refresh,card.refresh);
    focusKeyByElement.set(parts.select,binding.id+':'+card.id+':select:'+JSON.stringify(card.select));
    focusKeyByElement.set(parts.refresh,binding.id+':'+card.id+':refresh:'+JSON.stringify(card.refresh));
    parts.refresh.disabled=card.refresh_disabled;parts.refresh.setAttribute('aria-label',card.refresh_label);parts.refresh.title=card.refresh_label;
    node.querySelector(':scope > .fg-metric-slug').textContent=card.slug;
    paintBadge(parts.state,card.state);paintBadge(parts.freshness,card.observation);paintTime(parts.observed,card.observed);parts.scope.textContent=card.scope_label;
    const quotaSignature=JSON.stringify([card.quota_state,card.quota_message,card.quotas]);
    if(parts.quotaSignature!==quotaSignature){
      const rows=[];
      if(card.quota_state||card.quota_message){
        const unavailable=document.createElement('div');unavailable.className='fg-quota-unavailable';
        if(card.quota_state){const state=document.createElement('span');paintBadge(state,card.quota_state);unavailable.append(state);}
        const message=document.createElement('span');message.textContent=card.quota_message;unavailable.append(message);rows.push(unavailable);
      }
      for(const quota of card.quotas){
        const row=document.createElement('div');row.className='fg-quota';
        const meta=document.createElement('div');meta.className='fg-quota-meta';
        const label=document.createElement('span');label.className='fg-quota-label';label.textContent=quota.label;
        const used=document.createElement('span');used.className='fg-quota-value';used.textContent=quota.used_label;meta.append(label,used);row.append(meta);
        if(quota.percent!==null){
          const meter=document.createElement('meter');meter.className='fg-quota-meter';meter.min=0;meter.max=100;meter.setAttribute('value',quota.percent);
          meter.setAttribute('aria-label',quota.accessible_label);meter.setAttribute('aria-valuetext',quota.used_label);row.append(meter);
        }
        const reset=document.createElement('time');reset.className='fg-metric-time';paintTime(reset,quota.reset);row.append(reset);rows.push(row);
      }
      parts.quotas.replaceChildren(...rows);parts.quotaSignature=quotaSignature;
    }
    const metricSignature=JSON.stringify(card.metrics);
    if(parts.metricSignature!==metricSignature){
      const rows=card.metrics.map(metric=>{const row=document.createElement('div');row.className='fg-metric';const label=document.createElement('dt');label.textContent=metric.label;const value=document.createElement('dd');value.textContent=metric.value;value.title=metric.exact;value.setAttribute('aria-label',metric.label+': '+metric.exact);row.append(label,value);return row;});
      parts.metrics.replaceChildren(...rows);parts.metricSignature=metricSignature;
    }
    parts.details.hidden=!card.selected;
    const detailSignature=JSON.stringify(card.details);
    if(parts.detailSignature!==detailSignature){
      const rows=card.details.map(property=>{const row=document.createElement('div');row.className='fg-property';const label=document.createElement('dt');label.textContent=property.label;const value=document.createElement('dd');if(property.code){const code=document.createElement('code');code.textContent=property.value;value.append(code);}else value.textContent=property.value;row.append(label,value);return row;});
      parts.properties.replaceChildren(...rows);parts.detailSignature=detailSignature;
    }
    const at=host.children[index++];if(at!==node)host.insertBefore(node,at||null);
  }
  for(const node of [...host.children])if(!node.dataset.cardId||!keep.has(node.dataset.cardId))node.remove();
  if(!binding.cards.length){const empty=document.createElement('p');empty.className='fg-empty';empty.textContent=binding.empty_message;host.append(empty);}
}

// Keyed native disclosures preserve presentation focus/open state on refresh.
const timelineViews=new WeakMap();
function renderTimeline(binding){
  const host=element(binding.id);if(!host)return;
  const known=new Map([...host.children].filter(n=>n.dataset.eventId).map(n=>[n.dataset.eventId,n]));
  const keep=new Set();let index=0;
  for(const row of binding.rows){
    keep.add(row.event_id);let node=known.get(row.event_id),parts=node&&timelineViews.get(node);
    if(!parts){
      node=document.createElement('li');node.dataset.eventId=row.event_id;node.className='fg-timeline-row';
      const header=document.createElement('div');header.className='fg-timeline-header';
      const state=document.createElement('span');const time=document.createElement('time');header.append(state,time);
      const body=document.createElement('p');body.className='fg-timeline-summary';
      const details=document.createElement('details');const summary=document.createElement('summary');summary.textContent='Event details';
      const properties=document.createElement('dl');properties.className='fg-timeline-properties';details.append(summary,properties);
      const related=document.createElement('button');related.type='button';related.className='fg-timeline-related';related.textContent='Open linked task';related.addEventListener('click',()=>sendAction(related));details.append(related);node.append(header,body,details);parts={state,time,body,details,properties,related,signature:null};timelineViews.set(node,parts);
    }
    paintBadge(parts.state,row.badge);paintTime(parts.time,row.time);parts.body.textContent=row.summary;parts.body.hidden=!row.summary;parts.related.hidden=!row.related_action;parts.related.disabled=row.related_disabled;actionByElement.set(parts.related,row.related_action);focusKeyByElement.set(parts.related,binding.id+':'+row.event_id+':related:'+JSON.stringify(row.related_action));
    const signature=JSON.stringify(row.details);
    if(parts.signature!==signature){
      parts.properties.replaceChildren(...row.details.map(p=>{const block=document.createElement('div');const label=document.createElement('dt');label.textContent=p.label;const value=document.createElement('dd');value.textContent=p.value;block.append(label,value);return block;}));
      parts.signature=signature;
    }
    const at=host.children[index++];if(at!==node)host.insertBefore(node,at||null);
  }
  for(const node of [...host.children])if(!node.dataset.eventId||!keep.has(node.dataset.eventId))node.remove();
  if(!binding.rows.length){const empty=document.createElement('li');empty.className='fg-empty';empty.textContent=binding.empty_message;host.append(empty);}
}

function flowState(value){return FLOW_STATES.includes(value)?value:'upcoming';}
function flowConnectorSvg(dashed){
  const svg=document.createElementNS(SVG_NS,'svg');
  svg.setAttribute('viewBox','0 0 24 12');svg.setAttribute('width','24');svg.setAttribute('height','12');svg.setAttribute('aria-hidden','true');svg.setAttribute('focusable','false');
  const line=document.createElementNS(SVG_NS,'path');line.setAttribute('d','M1 6H17');line.setAttribute('stroke','currentColor');line.setAttribute('stroke-width','1.75');line.setAttribute('stroke-linecap','round');line.setAttribute('fill','none');
  if(dashed)line.setAttribute('stroke-dasharray','3 3');
  const head=document.createElementNS(SVG_NS,'path');head.setAttribute('d','M14 2.5L20.5 6L14 9.5');head.setAttribute('stroke','currentColor');head.setAttribute('stroke-width','1.75');head.setAttribute('stroke-linecap','round');head.setAttribute('stroke-linejoin','round');head.setAttribute('fill','none');
  svg.append(line,head);return svg;
}
function flowBranchSvg(kind){
  const svg=document.createElementNS(SVG_NS,'svg');
  svg.setAttribute('viewBox','0 0 18 18');svg.setAttribute('width','16');svg.setAttribute('height','16');svg.setAttribute('aria-hidden','true');svg.setAttribute('focusable','false');
  const path=document.createElementNS(SVG_NS,'path');
  path.setAttribute('d',kind==='loop'?'M14 6.5A5 5 0 1 0 14.5 11M14 3.5V7H10.5':'M4 3v5a3 3 0 0 0 3 3h7.5M11.5 8l3 3-3 3');
  path.setAttribute('stroke','currentColor');path.setAttribute('stroke-width','1.6');path.setAttribute('stroke-linecap','round');path.setAttribute('stroke-linejoin','round');path.setAttribute('fill','none');
  svg.append(path);return svg;
}
function renderFlowDiagram(binding){
  const host=element(binding.id);if(!host)return;
  let parts=flowDiagramViews.get(host);
  if(!parts||!host.contains(parts.header)){
    const header=document.createElement('div');header.className='fg-flow-header';
    const meta=document.createElement('div');meta.className='fg-flow-header-meta';
    const trackLabel=document.createElement('span');trackLabel.className='fg-flow-track-label';
    const currentBadge=document.createElement('span');
    meta.append(trackLabel,currentBadge);
    const summary=document.createElement('p');summary.className='fg-flow-summary';
    header.append(meta,summary);
    const track=document.createElement('ol');track.className='fg-flow-track';
    const branches=document.createElement('div');branches.className='fg-flow-branches';
    const trace=document.createElement('details');trace.className='fg-flow-trace';
    const traceSummary=document.createElement('summary');
    const hops=document.createElement('ol');hops.className='fg-flow-hops';
    trace.append(traceSummary,hops);
    const empty=document.createElement('p');empty.className='fg-empty';
    host.replaceChildren(header,track,branches,trace,empty);
    parts={header,trackLabel,currentBadge,summary,track,branches,trace,traceSummary,hops,empty,nodeSig:null,branchSig:null,hopSig:null};
    flowDiagramViews.set(host,parts);
  }
  const nodes=Array.isArray(binding.nodes)?binding.nodes:[];
  const branchList=Array.isArray(binding.branches)?binding.branches:[];
  const hopList=Array.isArray(binding.trace_hops)?binding.trace_hops:[];
  if(!nodes.length){
    parts.header.hidden=true;parts.track.hidden=true;parts.branches.hidden=true;parts.trace.hidden=true;parts.trace.open=false;
    parts.empty.hidden=false;parts.empty.textContent=binding.empty_message||'';
    parts.nodeSig=null;parts.branchSig=null;parts.hopSig=null;
    return;
  }
  parts.empty.hidden=true;parts.header.hidden=false;parts.track.hidden=false;parts.trace.hidden=!binding.trace_label&&!hopList.length;
  parts.trackLabel.textContent=binding.track_label||'';
  if(binding.current_badge)paintBadge(parts.currentBadge,binding.current_badge);
  parts.summary.textContent=binding.summary||'';
  const nodeSig=JSON.stringify(nodes);
  if(parts.nodeSig!==nodeSig){
    const priorSteps=new Map([...parts.track.children].filter(x=>x.dataset?.stageKey).map(x=>[x.dataset.stageKey,x]));
    const items=[];
    for(let i=0;i<nodes.length;i++){
      const node=nodes[i];const st=flowState(node.state);const stageId=String(node.id||'');
      const interactive=!!(node.action&&typeof node.action==='object');
      const key=(interactive?'btn:':'div:')+stageId;
      let step=priorSteps.get(key);let card;
      if(step&&step.firstElementChild){
        card=step.firstElementChild;
        step.className='fg-flow-step';step.dataset.state=st;
        while(step.children.length>1)step.lastElementChild.remove();
        card.replaceChildren();
      }else{
        step=document.createElement('li');step.className='fg-flow-step';step.dataset.state=st;step.dataset.stageKey=key;
        card=document.createElement(interactive?'button':'div');
        if(interactive){card.type='button';card.addEventListener('click',()=>sendAction(card));}
        step.append(card);
      }
      card.className=interactive?'fg-flow-node fg-flow-dot-button':'fg-flow-node';
      card.dataset.stageId=stageId;card.dataset.state=st;
      if(node.current)card.setAttribute('aria-current','step');else card.removeAttribute('aria-current');
      if(interactive){
        const sel=node.selected===true;
        card.dataset.selected=String(sel);
        card.setAttribute('aria-pressed',String(sel));
        actionByElement.set(card,node.action);
        focusKeyByElement.set(card,binding.id+':stage:'+stageId);
      }else{
        delete card.dataset.selected;card.removeAttribute('aria-pressed');
      }
      const head=document.createElement('div');head.className='fg-flow-node-head';
      const marker=document.createElement('span');marker.className='fg-flow-marker';marker.setAttribute('aria-hidden','true');marker.textContent=FLOW_MARKERS[st]||'○';
      const label=document.createElement('span');label.className='fg-flow-label';label.textContent=node.label||'';
      head.append(marker,label);
      if(node.count_label){
        const count=document.createElement('span');count.className='fg-flow-count';count.textContent=node.count_label;head.append(count);
      }
      card.append(head);
      if(node.metrics_label){
        const metrics=document.createElement('span');metrics.className='fg-flow-metrics';metrics.textContent=node.metrics_label;card.append(metrics);
      }
      if(node.detail){
        const detail=document.createElement('span');detail.className='fg-flow-detail';detail.textContent=node.detail;card.append(detail);
      }
      if(node.time){
        const time=document.createElement('time');time.className='fg-flow-time';paintTime(time,node.time);card.append(time);
      }
      if(i<nodes.length-1){
        const next=nodes[i+1];const nextSt=flowState(next.state);
        const edge=nextSt==='current'||(st==='completed'&&next.current)?'active':st==='completed'&&nextSt==='completed'?'traversed':(nextSt==='warning'||nextSt==='error'||nextSt==='cancelled')?'alert':'upcoming';
        const conn=document.createElement('span');conn.className='fg-flow-connector';conn.dataset.edge=edge;conn.setAttribute('aria-hidden','true');
        conn.append(flowConnectorSvg(edge==='upcoming'));
        step.append(conn);
      }
      items.push(step);
    }
    const sameOrder=parts.track.children.length===items.length&&items.every((el,idx)=>parts.track.children[idx]===el);
    if(!sameOrder)parts.track.replaceChildren(...items);
    parts.nodeSig=nodeSig;
  }
  parts.branches.hidden=!branchList.length;
  const branchSig=JSON.stringify(branchList);
  if(parts.branchSig!==branchSig){
    const cards=branchList.map(branch=>{
      const kind=branch.kind==='loop'?'loop':'exception';const st=flowState(branch.state);
      const el=document.createElement('div');el.className='fg-flow-branch';el.dataset.branchId=String(branch.id||'');el.dataset.kind=kind;el.dataset.state=st;
      const icon=document.createElement('span');icon.className='fg-flow-branch-icon';icon.setAttribute('aria-hidden','true');icon.append(flowBranchSvg(kind));
      const body=document.createElement('div');body.className='fg-flow-branch-body';
      const head=document.createElement('div');head.className='fg-flow-branch-head';
      const origin=document.createElement('span');origin.className='fg-flow-branch-origin';origin.textContent='From '+(branch.from_stage_label||'');
      const label=document.createElement('strong');label.className='fg-flow-branch-label';label.textContent=branch.label||'';
      head.append(label,origin);
      body.append(head);
      if(branch.detail){
        const detail=document.createElement('span');detail.className='fg-flow-branch-detail';detail.textContent=branch.detail;body.append(detail);
      }
      if(branch.time){
        const time=document.createElement('time');time.className='fg-flow-time';paintTime(time,branch.time);body.append(time);
      }
      el.append(icon,body);return el;
    });
    parts.branches.replaceChildren(...cards);parts.branchSig=branchSig;
  }
  parts.traceSummary.textContent=binding.trace_label||'Observed event path';
  const hopSig=JSON.stringify(hopList);
  if(parts.hopSig!==hopSig){
    if(!hopList.length){
      const emptyHop=document.createElement('li');emptyHop.className='fg-empty';emptyHop.textContent='No stage transitions recorded yet.';
      parts.hops.replaceChildren(emptyHop);
    }else{
      const rows=hopList.map(hop=>{
        const row=document.createElement('li');row.className='fg-flow-hop';row.dataset.hopId=String(hop.id||'');
        const seq=document.createElement('code');seq.className='fg-flow-hop-seq';seq.textContent=hop.sequence_label||'';
        const state=document.createElement('span');if(hop.badge)paintBadge(state,hop.badge);
        const time=document.createElement('time');time.className='fg-flow-time';if(hop.time)paintTime(time,hop.time);
        row.append(seq,state,time);
        if(hop.time?.exact&&hop.time.exact!==hop.time.label){
          const exact=document.createElement('code');exact.className='fg-flow-hop-exact';exact.textContent=hop.time.exact;row.append(exact);
        }
        if(hop.detail){
          const detail=document.createElement('span');detail.className='fg-flow-hop-detail';detail.textContent=hop.detail;row.append(detail);
        }
        return row;
      });
      parts.hops.replaceChildren(...rows);
    }
    parts.hopSig=hopSig;
  }
}

"#;
