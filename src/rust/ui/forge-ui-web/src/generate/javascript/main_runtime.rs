pub(super) const PART: &str = r#"function apply(view,acknowledgedSequence,hasWorkspaceWork){
  if(!view||typeof view!=='object')throw new Error('Invalid view');
  const focus=document.activeElement;
  const enteringEditor=Boolean(focus?.hasAttribute?.('data-enter-editor')&&activeEditor?.disabled);
  const focusKey=focusKeyByElement.get(focus);
  const priorTree=focus?.closest?.('[role="tree"]');
  const priorPane=focus?.closest?.('[data-pane]');
  const priorFooter=focus?.closest?.('.fg-pane-footer');
  const listNavigation=captureListNavigation(view.lists||[],focus);
  const origin=pendingActionOrigin;
  // Capture provenance before clearing its acknowledgement, including early
  // focus-return paths. Older views must not consume newer pending intent.
  if(origin?.sequence===acknowledgedSequence)pendingActionOrigin=null;
  let invalidatedFocus=null;
  const sourceTargets=[];
  const dialogBindings=[];
  for(const b of view.visibility||[]){
    const n=element(b.id);if(!n)continue;
    panelToggles.get(b.id)?.setAttribute('aria-expanded',String(b.visible));
    if(dialogs.has(b.id)){dialogBindings.push([n,b.visible]);continue;}
    n.hidden=!b.visible;
  }
  for(const sheet of sheets.values())if(sheet.open&&sheet.closest('[hidden]'))sheet.close();
  for(const b of view.texts||[]){const n=element(b.id);if(n){if(n.textContent!==b.text)n.textContent=b.text;n.dataset.tone=['neutral','accent','warning','error'].includes(b.tone)?b.tone:'neutral';}}
  for(const b of view.badges||[]){const n=element(b.id);if(n)paintBadge(n,b.badge);}
  for(const b of view.metric_cards||[])renderMetricCards(b);
  for(const b of view.timelines||[])renderTimeline(b);
  for(const b of view.flow_diagrams||[])renderFlowDiagram(b);
  for(const b of view.buttons||[]){const n=element(b.id);if(n){n.disabled=b.disabled;if(typeof b.pressed==='boolean')n.setAttribute('aria-pressed',String(b.pressed));actionByElement.set(n,b.action);if(n.closest('.fg-navigation')){if(typeof b.pressed==='boolean'?b.pressed:b.disabled)n.setAttribute('aria-current','page');else n.removeAttribute('aria-current');}}}
  for(const b of view.inputs||[]){
    const n=element(b.id);if(!n)continue;
    const context=JSON.stringify(b.action);const draft=inputDrafts.get(n);
    const sameContext=draft&&draft.context===context&&!b.disabled;
    // Browser drafts are presentation, never an accepted filter. Only the view
    // acknowledging this edit (or a later edit) can replace its same-context text.
    const pending=sameContext&&(draft.composing||draft.invalid||!Number.isSafeInteger(acknowledgedSequence)||acknowledgedSequence<draft.sequence);
    if(!pending){if(n.value!==b.value)n.value=b.value;inputDrafts.delete(n);n.setCustomValidity('');n.removeAttribute('aria-invalid');}
    n.disabled=b.disabled;actionByElement.set(n,b.action);n.dataset.maxBytes=String(b.max_bytes);
  }
  for(const b of view.checks||[]){
    const n=element(b.id);if(n?.type!=='checkbox')continue;
    const context=JSON.stringify(b.action);const draft=inputDrafts.get(n);
    const pending=draft&&draft.context===context&&!b.disabled&&(!Number.isSafeInteger(acknowledgedSequence)||acknowledgedSequence<draft.sequence);
    if(!pending){n.checked=b.checked===true;inputDrafts.delete(n);}
    n.disabled=b.disabled;actionByElement.set(n,b.action);
    const container=n.closest('label');if(container)container.hidden=b.visible===false;
    if(typeof b.label==='string'){const label=n.closest('label')?.querySelector('span');if(label)label.textContent=b.label;}
  }
  workspaceWork=hasWorkspaceWork===true;
  documentDirty=view.document_dirty===true;
  syncLeaveWarning();
  for(const b of view.choices||[]){
    const n=element(b.id);if(!n)continue;
    const signature=JSON.stringify(b.options);
    if(n.dataset.options!==signature){n.replaceChildren(...b.options.map(o=>{const x=document.createElement('option');x.value=o.value;x.textContent=o.label;return x;}));n.dataset.options=signature;}
    n.value=b.value;n.disabled=b.disabled;n.title=n.selectedOptions[0]?.textContent||'';
  }
  for(const b of view.lists||[]){
    const n=element(b.id);if(!n)continue;
    const prior=new Map([...n.children].filter(x=>x.dataset.rowId).map(x=>[x.dataset.rowId,x]));
    const keep=new Set();let rowIndex=0;
    for(const row of b.rows){
      const key=String(row.id);keep.add(key);let item=prior.get(key);
      if(!item){
        item=document.createElement('div');item.dataset.rowId=key;
        const toggle=document.createElement('button');toggle.type='button';toggle.className='fg-toggle';toggle.tabIndex=-1;
        const select=document.createElement('button');select.type='button';select.className='fg-row-select';select.setAttribute('role','treeitem');select.tabIndex=-1;
        const glyph=document.createElement('span');glyph.className='fg-glyph';glyph.setAttribute('aria-hidden','true');
        const label=document.createElement('span');label.className='fg-row-label';
        const secondary=document.createElement('span');secondary.className='fg-row-secondary';select.append(glyph,label,secondary);item.append(toggle,select);
        toggle.addEventListener('click',()=>sendAction(toggle));select.addEventListener('click',()=>sendAction(select));
      }
      item.className='fg-tree-row fg-depth-'+Math.min(64,Math.max(0,Number(row.depth)||0));item.dataset.selected=String(row.selected);item.dataset.parent=row.parent??'';item.dataset.icon=['folder','document'].includes(row.icon)?row.icon:'symbol';
      const [toggle,select]=item.children;
      toggle.hidden=row.expanded===null||!row.toggle;toggle.disabled=!row.toggle;toggle.textContent=row.expanded?'▾':'▸';toggle.setAttribute('aria-label',(row.expanded?'Collapse ':'Expand ')+row.label);
      // Includes accepted context, but never persists it in URLs, storage or DOM attributes.
      focusKeyByElement.set(toggle,b.id+':'+key+':toggle:'+JSON.stringify(row.toggle));focusKeyByElement.set(select,b.id+':'+key+':select:'+JSON.stringify(row.action));
      actionByElement.set(toggle,row.toggle);actionByElement.set(select,row.action);
      select.setAttribute('aria-level',String(row.depth+1));select.setAttribute('aria-selected',String(row.selected));
      if(row.expanded===null)select.removeAttribute('aria-expanded');else select.setAttribute('aria-expanded',String(row.expanded));
      select.children[0].textContent=row.glyph||'';select.children[1].textContent=row.label;select.children[2].textContent=row.secondary;
      let summary=select.querySelector(':scope > .fg-row-summary');
      if(row.summary){
        item.dataset.summary='true';
        if(!summary){summary=document.createElement('span');summary.className='fg-row-summary';const badge=document.createElement('span');const tag=document.createElement('code');tag.className='fg-row-tag';const time=document.createElement('time');time.className='fg-row-time';summary.append(badge,tag,time);select.append(summary);}
        paintBadge(summary.children[0],row.summary.badge);summary.children[1].textContent=row.summary.tag;paintTime(summary.children[2],row.summary.time);
      }else{delete item.dataset.summary;summary?.remove();}
      const description=n.classList?.contains('fg-stacked-tree')?row.secondary:row.kind_label;
      const accessible=description?row.label+', '+description:row.label;
      select.setAttribute('aria-label',row.summary?[row.label,row.summary.badge.label,row.summary.tag,row.summary.time.label].join(', '):accessible);select.title=row.label;
      // Preserve stable rows and their scroll anchor; moving every existing node
      // would transiently reorder the list even when its accepted order is unchanged.
      const at=n.children[rowIndex++];if(at!==item)n.insertBefore(item,at||null);
    }
    for(const x of [...n.children])if(!x.dataset.rowId||!keep.has(x.dataset.rowId))x.remove();
    if(!b.rows.length){const p=document.createElement('p');p.className='fg-empty';p.textContent=b.empty_message;n.append(p);}
    const rows=[...n.querySelectorAll('.fg-row-select')];
    const tab=rows.find(x=>focusKeyByElement.get(x)===focusKey)||rows.find(x=>x.tabIndex===0)||rows.find(x=>x.getAttribute('aria-selected')==='true')||rows[0];
    for(const row of rows)row.tabIndex=row===tab?0:-1;
    n.tabIndex=rows.length?-1:0;
    const readout=element(b.id+'-full-name');if(readout && (!focusKey || !rows.some(x=>focusKeyByElement.get(x)===focusKey)))readout.textContent='';
  }
  for(const b of view.transcripts||[]){
    const n=element(b.id);if(!n?.hasAttribute('data-transcript'))continue;
    const conversation=String(b.conversation);
    const follow=n.dataset.conversation!==conversation||n.scrollHeight-n.scrollTop-n.clientHeight<48;
    n.dataset.conversation=conversation;
    if(!b.messages.length){
      if(!n.firstChild?.classList.contains('fg-empty')){
        const empty=document.createElement('p');
        empty.className='fg-empty';
        empty.textContent=n.dataset.transcriptEmpty??'';
        n.replaceChildren(empty);
      }
      continue;
    }
    const current=[...n.querySelectorAll('.fg-message')];
    for(const [i,message] of b.messages.entries()){
      let node=current[i];
      if(!node){
        node=document.createElement('article');node.className='fg-message';
        node.append(document.createElement('strong'),document.createElement('p'));
        if(i===0)n.replaceChildren(node);else n.append(node);
      }
      const role=message.role==='user'?'user':'assistant';
      node.dataset.role=role;
      const label=role==='user'?n.dataset.transcriptUser:b.assistant_label??n.dataset.transcriptAssistant;
      const heading=node.children[0];
      heading.textContent=label??'';
      const previous=node.children[1];
      const existingNotice=node.querySelector(':scope > .fg-message-notice');
      if(typeof message.notice==='string'){
        const notice=existingNotice||document.createElement('p');
        notice.className='fg-message-notice';
        if(notice.textContent!==message.notice)notice.textContent=message.notice;
        if(!existingNotice)node.append(notice);
      }else existingNotice?.remove();
      const html=role==='assistant'&&typeof message.rendered_html==='string'&&message.rendered_html;
      if(html){
        if(transcriptViews.get(node)===html)continue;
        const body=previous.tagName==='DIV'?previous:document.createElement('div');
        body.className='fg-message-body';
        setMarkdown(body,message.rendered_html);
        if(body!==previous)previous.replaceWith(body);
        transcriptViews.set(node,html);
      }else{
        transcriptViews.delete(node);
        const body=previous.tagName==='P'?previous:document.createElement('p');
        body.className='fg-message-body';
        if(body.textContent!==message.content)body.textContent=message.content;
        if(body!==previous)previous.replaceWith(body);
      }
    }
    for(const stale of current.slice(b.messages.length))stale.remove();
    if(follow)n.scrollTop=n.scrollHeight;
  }
  for(const b of view.tables||[]){
    const n=element(b.id);if(!n)continue;
    const parts=[];for(const row of b.rows){const property=document.createElement('div');property.className='fg-property';const t=document.createElement('dt');t.textContent=row.label;const d=document.createElement('dd');d.textContent=row.value;property.append(t,d);parts.push(property);}n.replaceChildren(...parts);
  }
  // Source windows are selected and bounded by WASM. The renderer only creates
  // numbered safe-text lines and projects the accepted declaration span.
  for(const b of view.sources||[]){
    const n=element(b.id);if(!n||!n.hasAttribute('data-source-view'))continue;
    const context=JSON.stringify(b.context);const span=JSON.stringify(b.target_span);
    const format=sourceFormats.get(n);
    if(format){
      const fileContext=JSON.stringify([b.context?.report,b.context?.entry]);
      updateSourceFormat(format,fileContext,b.markdown);
    }
    const prior=sourceViews.get(n);
    if(prior&&prior.context===context&&prior.text===b.text&&prior.first===b.first_line&&prior.column===b.first_column&&prior.span===span)continue;
    if(typeof b.text!=='string'||b.text.length>65536||!Number.isSafeInteger(b.first_line)||b.first_line<1||!Number.isSafeInteger(b.first_column)||b.first_column<0)throw new Error('Invalid source window');
    const lines=b.text===''?[]:b.text.split('\n');
    if(lines.length>257)throw new Error('Source line window limit');
    // A trailing newline belongs to the preceding displayed line, rather than
    // manufacturing an additional empty line beyond the model's window.
    if(lines.length&&lines[lines.length-1]==='')lines.pop();
    const parts=[];let selected=null;
    for(let i=0;i<lines.length;i++){
      const line=b.first_line+i;const row=document.createElement('span');row.className='fg-source-line';row.dataset.line=String(line);
      const number=document.createElement('span');number.className='fg-source-number';number.tabIndex=-1;number.setAttribute('role','group');number.setAttribute('aria-label','Source line '+line+(i===0&&b.first_column>0?', continued':''));number.textContent=String(line)+(i===0&&b.first_column>0?'↪':'');
      const text=document.createElement('span');text.className='fg-source-text';text.textContent=lines[i];
      const target=b.target_span;const marked=target&&line>=target.start.line&&(line<target.end.line||(line===target.end.line&&target.end.column>0));
      row.dataset.highlight=String(Boolean(marked));if(marked&&!selected)selected=row;
      row.append(number,text);parts.push(row);
    }
    n.replaceChildren(...parts);n.scrollLeft=0;n.scrollTop=0;
    updateSourceOverflow(n);
    sourceViews.set(n,{context,text:b.text,first:b.first_line,column:b.first_column,span});
    if(parts.length)sourceTargets.push(selected||parts[0]);
  }
  for(const b of view.panes||[]){
    for(const state of layouts.values()){
      const pane=state.panes.find(p=>p.id===b.id);if(!pane)continue;
      const context=JSON.stringify(b.context);
      // Preserve only an acknowledged direct action (or newer pending direct
      // intent), not a pane switch that restored a stale row while waiting.
      const direct=origin?.pane===pane&&Number.isSafeInteger(acknowledgedSequence)&&acknowledgedSequence>0&&acknowledgedSequence<=origin.sequence;
      if(state.context.get(b.id)!==context){
        state.context.set(b.id,context);
        if(!direct){
          state.focus.delete(b.id);
          state.resetScroll.add(b.id);
          if(pane.contains(focus))invalidatedFocus=paneFocus(pane);
        }
      }
      if(Number.isSafeInteger(b.reveal)&&b.reveal>0&&state.reveal.get(b.id)!==b.reveal){
        state.reveal.set(b.id,b.reveal);
        if(state.narrow.matches&&!direct){openPane(state,pane);state.active=pane.id;invalidatedFocus=paneFocus(pane);}
      }
    }
  }
  for(const state of layouts.values())updateLayout(state);
  // A still-valid row in the destination pane owns keyboard/scroll intent.
  // Showing new source must not scroll that row out of view. External navigation
  // invalidates old pane focus above and is free to reveal the accepted source.
  let sourceFocus=null;
  for(const target of sourceTargets){
    const pane=target.closest('[data-pane]');
    const direct=origin?.pane===pane&&Number.isSafeInteger(acknowledgedSequence)&&acknowledgedSequence>0&&acknowledgedSequence<=origin.sequence;
    if(!visible(target)||(direct&&!focus.disabled)||(focusKey&&priorPane===pane&&!invalidatedFocus))continue;
    // The bounded gutter anchor remains visible even when a source line is wider
    // than the viewport. Focus follows the code instead of an offscreen heading.
    const source=target.closest('[data-source-view]');
    if(source&&target.dataset.highlight==='true'){
      // Put the declaration start at the top of this source window before
      // revealing it in outer scroll containers. Nearest alone can leave the
      // selected declaration at the bottom, showing mostly preceding code.
      source.scrollTop+=target.getBoundingClientRect().top-source.getBoundingClientRect().top-source.clientTop;
    }
    const anchor=target.children[0];anchor.scrollIntoView({block:'nearest',inline:'nearest'});
    const heading=pane?paneFocus(pane):null;
    if((heading&&(invalidatedFocus===heading||focus===heading))||(direct&&focus.disabled))sourceFocus=anchor;
  }
  const focusedDialog=focus?.closest?.('[data-modal]');
  const listFocus=finishListNavigation(listNavigation,focus,origin,acknowledgedSequence);
  for(const [n,show] of dialogBindings)if(!show&&n.open)n.close();
  for(const [n,show] of dialogBindings)if(show&&!n.open){
    n.showModal();
    element(n.dataset.initialFocus)?.focus();
    return;
  }
  if(focusedDialog&&!focusedDialog.open&&document.activeElement!==document.body&&visible(document.activeElement))return;
  if(enteringEditor&&!activeEditor.disabled&&visible(activeEditor)){activeEditor.focus({preventScroll:true});return;}
  if(visible(sourceFocus)){sourceFocus.focus({preventScroll:true});return;}
  if(visible(invalidatedFocus)){invalidatedFocus.focus();return;}
  if(visible(listFocus)){listFocus.focus({preventScroll:true});return;}
  if(focusKey){const same=[...document.querySelectorAll('.fg-row-select,.fg-toggle,.fg-timeline-related')].find(n=>focusKeyByElement.get(n)===focusKey);if(visible(same)){same.focus({preventScroll:true});return;}}
  // Only repair focus that this rendering invalidated. Background results do not steal it.
  if(focus!==document.body && (!focus.isConnected||!visible(focus))){
    const controlled=element(focus.getAttribute?.('aria-controls'));
    const revealedInput=visible(controlled)&&[...controlled.querySelectorAll('textarea,input,select')].find(n=>!n.disabled&&visible(n));
    if(revealedInput){revealedInput.focus({preventScroll:true});return;}
    const footerControl=priorFooter&&[...priorFooter.querySelectorAll(':is(textarea,input,button):not(:disabled)')].find(visible);
    let target=footerControl||(visible(priorTree)?priorTree.querySelector('.fg-row-select[tabindex="0"]')||priorTree:visible(priorPane)?paneFocus(priorPane):null);
    if(!target){
      const controls=[...document.querySelectorAll('.fg-screen:not([hidden]) :is(select,input,button):not(:disabled)')].filter(visible);
      target=controls.find(n=>n.classList.contains('fg-button-primary'))||controls[0];
    }
    if(visible(target))target.focus({preventScroll:true});
  }
}
function start(){
  if(worker||fatalState)return;
  leaving=false;
  clearProtected();
  try{
    const workerUrl=document.documentElement.dataset.worker||'/worker.js';
    const owned=new Worker(workerUrl,{name:tabKey()});worker=owned;
    const entryFragment=location.hash.length>1&&location.hash.length<=129?location.hash.slice(1):null;
    owned.onmessage=({data})=>{
      if(worker!==owned||fatalState)return;
      try{
        if(data.kind==='view')apply(data.view,data.presentation_sequence,data.has_workspace_work);
        else if(data.kind==='fatal')fatal(data.message);
        else if(data.kind==='workspace_flushed')finishReload?.();
        else if(data.kind==='workspace_navigation_flushed')finishNavigation(data);
        else if(data.kind==='clear_navigation_cache')writeNavigationCache(null);
        else if(data.kind==='navigation_checkpoint')owned.postMessage({navigation_checkpoint_saved:{id:data.id,saved:writeNavigationCache(data.cache)}});
        else if(data.kind==='save_checkpoint')writeLocalCheckpoint(data.value);
        else if(data.kind==='navigate'&&typeof data.url==='string'){
          const target=new URL(data.url,location.href);
          if(target.protocol==='http:'||target.protocol==='https:'){leaving=true;syncLeaveWarning();location.assign(target.href);}
        }
        else if(data.kind==='entry_applied'&&data.fragment===entryFragment&&location.hash==='#'+entryFragment)history.replaceState(history.state,'',location.pathname+location.search);
      }catch(_){fatal('Could not display the checked view. Reload to retry.');}
    };
    owned.onerror=()=>{if(worker===owned)fatal('The Rust worker could not start. Reload to retry.');};
    const cache=readNavigationCache();
    if(cache)owned.postMessage({workspace_navigation_cache:cache});
    const localCheckpoint=readLocalCheckpoint();
    if(localCheckpoint)owned.postMessage({local_checkpoint:localCheckpoint});
    if(entryFragment)owned.postMessage({entry_fragment:entryFragment});
  }catch(_){fatal('This browser cannot start the required worker. Reload to retry.');}
}
for(const group of document.querySelectorAll('[data-source-formats]')){
  const format={
    controls:group.querySelector('[data-source-format]'),
    raw:group.querySelector('[data-source-raw]'),
    preview:group.querySelector('[data-source-preview]'),
    unavailable:group.querySelector('[data-source-preview-unavailable]'),
    rawButton:group.querySelector('[data-source-mode="raw"]'),
    displayButton:group.querySelector('[data-source-mode="display"]'),
    context:null,html:null,rendered:null,showDisplay:false,
  };
  sourceFormats.set(format.raw.querySelector('[data-source-view]'),format);
  format.rawButton.addEventListener('click',()=>{format.showDisplay=false;showSourceFormat(format);});
  format.displayButton.addEventListener('click',()=>{format.showDisplay=true;showSourceFormat(format);});
}
for(const n of document.querySelectorAll('select[data-action]'))n.addEventListener('change',()=>sendAction(n,n.value));
for(const n of document.querySelectorAll('button[data-action]'))n.addEventListener('click',()=>{
  const check=n.dataset.checkInput;
  if(!check||element(check)?.reportValidity())sendAction(n);
});
for(const n of document.querySelectorAll('input[type=checkbox][data-action]'))n.addEventListener('change',()=>{
  if(!visible(n)||n.disabled||!actionByElement.get(n))return;
  if(presentationSequence>=2147483647){fatal('The presentation message limit was reached. Reload to retry.');return;}
  const sequence=++presentationSequence;
  inputDrafts.set(n,{context:JSON.stringify(actionByElement.get(n)),sequence,invalid:false});
  sendAction(n,n.checked,sequence);
});
for(const n of document.querySelectorAll('input[data-action]:not([type=checkbox]),textarea[data-action]')){
  function updateInput(){
    if(!visible(n)||n.disabled||!actionByElement.get(n))return;
    const context=JSON.stringify(actionByElement.get(n));
    const max=Number(n.dataset.maxBytes)||256;
    if(new TextEncoder().encode(n.value).length>max){
      inputDrafts.set(n,{context,invalid:true});
      n.setCustomValidity('Use at most '+max+' UTF-8 bytes. This draft has not been applied.');
      n.setAttribute('aria-invalid','true');n.reportValidity();syncLeaveWarning();return;
    }
    if(presentationSequence>=2147483647){fatal('The presentation message limit was reached. Reload to retry.');return;}
    const sequence=++presentationSequence;inputDrafts.set(n,{context,sequence,invalid:false});
    n.setCustomValidity('');n.removeAttribute('aria-invalid');sendAction(n,n.value,sequence);
    syncLeaveWarning();
  }
  n.addEventListener('input',event=>{if(!event?.isComposing&&!inputDrafts.get(n)?.composing)updateInput();});
  n.addEventListener('compositionstart',()=>{
    const action=actionByElement.get(n);
    if(action&&visible(n)&&!n.disabled)inputDrafts.set(n,{context:JSON.stringify(action),composing:true});
  });
  n.addEventListener('compositionend',()=>{if(inputDrafts.get(n)?.composing){inputDrafts.delete(n);updateInput();}});
}
for(const n of document.querySelectorAll('[data-sheet-open]'))n.addEventListener('click',()=>openSheet(sheets.get(n.dataset.sheetOpen),n));
for(const n of document.querySelectorAll('[data-sheet-close]'))n.addEventListener('click',()=>sheets.get(n.dataset.sheetClose)?.close());
for(const sheet of sheets.values()){
  sheet.addEventListener('click',event=>{
    if(event.target!==sheet)return;
    const box=sheet.getBoundingClientRect();
    if(event.clientX<box.left||event.clientX>box.right||event.clientY<box.top||event.clientY>box.bottom)sheet.close();
  });
  sheet.addEventListener('close',()=>{
    for(const trigger of document.querySelectorAll('[data-sheet-open]'))if(trigger.dataset.sheetOpen===sheet.id)trigger.setAttribute('aria-expanded','false');
    const opener=sheetOpeners.get(sheet);
    const active=document.activeElement;
    const repair=active===document.body||sheet.contains(active)||!visible(active);
    if(repair&&![...sheets.values(),...dialogs.values()].some(n=>n.open)&&visible(opener)&&!opener.disabled)opener.focus({preventScroll:true});
  });
}
for(const n of dialogs.values())n.addEventListener('cancel',event=>{event.preventDefault();tell({kind:n.dataset.modal});});
for(const n of document.querySelectorAll('form[data-action]'))n.addEventListener('submit',e=>{e.preventDefault();const input=n.querySelector('input[name="value"]');if(!input||n.querySelector('button')?.disabled)return;const value=input.value;input.value='';sendAction(n,value);});
for(const n of document.querySelectorAll('[data-reload]'))n.addEventListener('click',()=>{
  if(hasWork()&&leaveDialog)leaveDialog.showModal();
  else reloadPage();
});
leaveDialog?.querySelector('[data-leave-stay]')?.addEventListener('click',()=>leaveDialog.close());
leaveDialog?.querySelector('[data-leave-confirm]')?.addEventListener('click',()=>{leaveDialog.close();reloadPage();});
for(const n of document.querySelectorAll('[data-compact-toolbar]'))n.addEventListener('click',()=>{
  n.setAttribute('aria-expanded',String(n.getAttribute('aria-expanded')!=='true'));
});
for(const n of document.querySelectorAll('[data-source-wrap]'))n.addEventListener('click',()=>{
  const source=element(n.getAttribute('aria-controls'));
  if(!source?.hasAttribute('data-source-view'))return;
  const wrap=source.dataset.wrap!=='true';
  source.dataset.wrap=String(wrap);
  n.setAttribute('aria-pressed',String(wrap));
  if(wrap)source.scrollLeft=0;
  updateSourceOverflow(source);
});
for(const frame of document.querySelectorAll('[data-source-frame]')){
  const source=frame.querySelector('[data-source-view]');
  source.addEventListener('scroll',()=>updateSourceOverflow(source),{passive:true});
  new ResizeObserver(()=>updateSourceOverflow(source)).observe(source);
}
for(const tree of document.querySelectorAll('[role="tree"]')){
  tree.addEventListener('focusin',e=>{
    const row=e.target.closest('.fg-row-select');if(!row)return;
    for(const n of tree.querySelectorAll('.fg-row-select'))n.tabIndex=n===row?0:-1;
    const readout=element(tree.id+'-full-name');if(readout)readout.textContent=row.querySelector('.fg-row-label').textContent;
  });
  tree.addEventListener('keydown',e=>{
    if(e.altKey||e.ctrlKey||e.metaKey)return;
    const rows=[...tree.querySelectorAll('.fg-row-select')];const index=rows.indexOf(document.activeElement);if(index<0)return;
    const current=rows[index];let next=index;
    if(e.key==='ArrowDown')next=Math.min(index+1,rows.length-1);
    else if(e.key==='ArrowUp')next=Math.max(index-1,0);
    else if(e.key==='Home')next=0;
    else if(e.key==='End')next=rows.length-1;
    else if(e.key==='ArrowRight'){
      if(current.getAttribute('aria-expanded')==='false')sendAction(current.parentElement.children[0]);
      else {const child=rows.find(n=>n.parentElement.dataset.parent===current.parentElement.dataset.rowId);if(child)focusRow(child);}
      e.preventDefault();return;
    }else if(e.key==='ArrowLeft'){
      if(current.getAttribute('aria-expanded')==='true'&&actionByElement.get(current.parentElement.children[0]))sendAction(current.parentElement.children[0]);
      else {const parent=rows.find(n=>n.parentElement.dataset.rowId===current.parentElement.dataset.parent);if(parent)focusRow(parent);}
      e.preventDefault();return;
    }else if(e.key.length===1 && e.key!==' '){
      const now=Date.now();const prior=typeahead.get(tree);const text=((prior&&now-prior.at<700?prior.text:'')+e.key.toLocaleLowerCase()).slice(0,256);typeahead.set(tree,{text,at:now});
      const ordered=rows.slice(index+1).concat(rows.slice(0,index+1));const target=ordered.find(n=>n.querySelector('.fg-row-label').textContent.toLocaleLowerCase().startsWith(text));if(target)focusRow(target);e.preventDefault();return;
    }else return;
    e.preventDefault();focusRow(rows[next]);
  });
}
function paneFocus(pane){
  const heading=element(pane.id+'-heading');if(visible(heading))return heading;
  const anchor=pane.querySelector('[data-pane-focus]');if(anchor&&!anchor.hidden)return anchor;
  return [...pane.querySelectorAll('[data-pane-focus], [role="tree"], textarea, input, button, [data-bind-text]')].find(n=>visible(n)&&!n.disabled)||pane;
}
function paneControl(state,pane){const options=element(state.root.id+'-options');if(options?.hasAttribute('data-sheet'))openSheet(options,element(state.root.id+'-options-toggle'));else if(options)options.open=true;return element(pane.id+'-toggle')||element(pane.id+'-switch');}
function updateLayout(state){
  state.root.dataset.narrow=String(state.narrow.matches);
  if(!state.narrow.matches && state.grid.clientWidth){
    const sides=state.panes.filter(p=>state.open.has(p.id)&&(p.dataset.pane==='leading'||p.dataset.pane==='trailing'));
    let excess=sides.reduce((sum,p)=>sum+state.sizes.get(p.id)+6,Number(state.main.dataset.min))-state.grid.clientWidth;
    for(const pane of sides.slice().reverse()){if(excess<=0)break;const old=state.sizes.get(pane.id);const next=Math.max(Number(pane.dataset.min),old-excess);state.sizes.set(pane.id,next);excess-=old-next;}
  }
  for(const pane of state.panes){
    const open=state.open.has(pane.id);const show=open&&(!state.narrow.matches||state.active===pane.id);
    pane.hidden=!show;
    // A hidden pane has no scroll box. Apply the queued reset only once visible.
    if(show&&state.resetScroll.has(pane.id)){
      const body=pane.querySelector('.fg-pane-body');if(body)body.scrollTop=0;
      state.resetScroll.delete(pane.id);
    }
    const position=pane.dataset.pane;const size=state.sizes.get(pane.id);
    if(position!=='main'){state.grid.style.setProperty('--'+position+'-size',open?size+'px':'0px');state.grid.style.setProperty('--'+position+'-divider',open?'6px':'0px');}
    const separator=element(pane.id+'-separator');if(separator){separator.hidden=!show||state.narrow.matches;separator.setAttribute('aria-valuenow',String(size));}
    const toggle=element(pane.id+'-toggle');if(toggle)toggle.setAttribute('aria-expanded',String(open));
    const tab=element(pane.id+'-switch');if(tab)tab.setAttribute('aria-pressed',String(state.narrow.matches?state.active===pane.id:open));
  }
}
function openPane(state,pane){
  if(state.singleSecondary&&(pane.dataset.pane==='trailing'||pane.dataset.pane==='bottom')){
    for(const other of state.panes)if(other!==pane&&(other.dataset.pane==='trailing'||other.dataset.pane==='bottom'))state.open.delete(other.id);
  }
  state.open.add(pane.id);
}
function defaultPanes(panes,singleSecondary){return new Set(panes.filter(p=>!singleSecondary||p.dataset.pane!=='bottom').map(p=>p.id));}
function togglePane(state,pane){
  const focused=pane.contains(document.activeElement)||document.activeElement===element(pane.id+'-separator');
  if(state.open.has(pane.id)){state.open.delete(pane.id);if(state.active===pane.id)state.active=state.main.id;}
  else {openPane(state,pane);if(state.narrow.matches)state.active=pane.id;}
  updateLayout(state);if(focused)paneControl(state,pane)?.focus();
}
function resizePane(state,pane,value){state.sizes.set(pane.id,Math.max(Number(pane.dataset.min),Math.min(Number(pane.dataset.max),Math.round(value))));updateLayout(state);}
for(const root of document.querySelectorAll('[data-layout]')){
  const panes=[...root.querySelector('.fg-panes').children].filter(n=>n.hasAttribute('data-pane'));
  const main=panes.find(n=>n.dataset.pane==='main');if(!main)continue;
  const local=selector=>[...root.querySelectorAll(selector)].filter(n=>n.closest('[data-layout]')===root);
  const singleSecondary=root.dataset.singleSecondary==='true';
  const state={root,grid:root.querySelector('.fg-panes'),panes,main,singleSecondary,open:defaultPanes(panes,singleSecondary),sizes:new Map(panes.map(n=>[n.id,Number(n.dataset.default)])),active:root.dataset.headerOptions==='true'?(panes.find(p=>p.dataset.pane==='leading')||main).id:main.id,narrow:matchMedia('(max-width:800px)'),focus:new Map(),context:new Map(),reveal:new Map(),resetScroll:new Set()};layouts.set(root.id,state);
  for(const pane of panes)pane.addEventListener('focusin',e=>{if(e.target.closest('[data-layout]')===root)state.focus.set(pane.id,{node:e.target,key:focusKeyByElement.get(e.target)});});
  for(const n of local('[data-pane-reveal]'))n.addEventListener('click',()=>{
    const pane=panes.find(p=>p.id===n.dataset.paneReveal);if(!pane)return;
    openPane(state,pane);state.active=pane.id;updateLayout(state);
    const target=state.focus.get(pane.id);if(target?.node.isConnected&&visible(target.node)&&(target.key===undefined||focusKeyByElement.get(target.node)===target.key))target.node.focus();else paneFocus(pane)?.focus();
  });
  for(const n of local('[data-pane-toggle]'))n.addEventListener('click',()=>{const pane=panes.find(p=>p.id===n.dataset.paneToggle);if(pane)togglePane(state,pane);});
  for(const n of local('[data-pane-switch]'))n.addEventListener('click',()=>{
    const pane=panes.find(p=>p.id===n.dataset.paneSwitch);if(!pane)return;
    if(!state.narrow.matches&&pane!==main){togglePane(state,pane);return;}
    openPane(state,pane);state.active=pane.id;updateLayout(state);
    const target=state.focus.get(pane.id);if(target?.node.isConnected&&visible(target.node)&&(target.key===undefined||focusKeyByElement.get(target.node)===target.key))target.node.focus();else paneFocus(pane)?.focus();
  });
  root.querySelector('[data-layout-reset]').addEventListener('click',()=>{state.open=defaultPanes(panes,state.singleSecondary);state.sizes=new Map(panes.map(n=>[n.id,Number(n.dataset.default)]));state.active=main.id;updateLayout(state);});
  for(const separator of local('[data-resize-pane]')){
    const pane=panes.find(p=>p.id===separator.dataset.resizePane);const position=pane.dataset.pane;let drag=null;
    separator.addEventListener('keydown',e=>{
      if(e.altKey||e.ctrlKey||e.metaKey)return;
      const step=e.shiftKey?40:10;let size=state.sizes.get(pane.id);
      if(e.key==='Enter'){e.preventDefault();togglePane(state,pane);return;}
      if(e.key==='Home')size=Number(pane.dataset.min);else if(e.key==='End')size=Number(pane.dataset.max);
      else if(position==='bottom'&&(e.key==='ArrowUp'||e.key==='ArrowDown'))size+=e.key==='ArrowUp'?step:-step;
      else if(position!=='bottom'&&(e.key==='ArrowLeft'||e.key==='ArrowRight'))size+=(e.key==='ArrowRight'?step:-step)*(position==='trailing'?-1:1);else return;
      e.preventDefault();resizePane(state,pane,size);
    });
    separator.addEventListener('pointerdown',e=>{if(e.button!==0)return;drag={at:position==='bottom'?e.clientY:e.clientX,size:state.sizes.get(pane.id)};separator.setPointerCapture(e.pointerId);separator.focus();e.preventDefault();});
    separator.addEventListener('pointermove',e=>{if(!drag)return;const delta=(position==='bottom'?e.clientY:e.clientX)-drag.at;resizePane(state,pane,drag.size+delta*(position==='leading'?1:-1));});
    for(const name of ['pointerup','pointercancel','lostpointercapture'])separator.addEventListener(name,()=>{drag=null;});
  }
  state.narrow.addEventListener('change',()=>{const focus=document.activeElement;const pane=panes.find(p=>p.contains(focus));if(pane){state.active=pane.id;openPane(state,pane);}updateLayout(state);if(!visible(focus)&&focus!==document.body)element(state.active+'-switch')?.focus();});
  new ResizeObserver(()=>updateLayout(state)).observe(state.grid);
  updateLayout(state);
}
document.addEventListener('visibilitychange',()=>{
  if(document.visibilityState==='hidden'&&!leaving)worker?.postMessage({flush_workspace:'background'});
});
window.addEventListener('pagehide',()=>{
  finishReload=null;
  if(navigation){clearTimeout(navigation.timer);navigation=null;}
  navigationStatus('');
  if(leaveDialog?.open)leaveDialog.close();
  stop();
});
window.addEventListener('pageshow',start);start();
"#;
