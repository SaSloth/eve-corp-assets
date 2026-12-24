'use strict';
(function(){
  const root=$('view-procurement'), endpoint='/api/characters/procurement';
  let state, owner=0, busy=false, filter='open', selected='', note='', error=false;
  const actionButton=(action,label,css='',extra='')=>`<button type="button" class="btn ${css}" data-action="${action}" ${extra}>${label}</button>`;
  const ready=t=>!!t.updated && t.fit.items.length>0;
  const title=f=>f.hull==='Curse'?'诅咒 · Curse':f.hull==='Huginn'?'休津 · Huginn':f.hull;
  const parts=t=>[{type_id:t.fit.ship_type_id,name:t.fit.hull,quantity:1},...t.fit.items];
  function list(tasks){
    const lines=new Map();
    for(const t of tasks)for(const part of parts(t)){
      const key=part.type_id;
      let row=lines.get(key);
      if(!row)lines.set(key,row={name:part.name,qty:0});
      row.qty+=part.quantity*t.qty;
      if(!Number.isSafeInteger(row.qty))throw Error('总数量过大，请分批复制');
    }
    return Array.from(lines.values(),r=>`${r.name}\t${r.qty}`).join('\n');
  }
  let source='personal', corporate=[], query='', choice='', cursor=0, matches=[];
  const corp=()=>source==='corp';
  const catalog=()=>corp()?corporate:state.catalog;
  const picked=()=>catalog().find(f=>String(f.id)===choice);
  const labels={
    'Curse':'诅咒','Huginn':'休津 修津','Apocalypse Navy Issue':'海灾 海军灾难','Basilisk':'巴盖蜥',
    'Nightmare':'噩梦','Machariel':'马克瑞 马克','Barghest':'巴盖斯','Guardian':'守卫',
    'Scimitar':'曲剑','Leshak':'勒沙克','Claymore':'月刃','Stormbringer':'风暴使者',
    'Drake Navy Issue':'海幼 海军幼龙','Rokh':'鹏鲲','Scorpion':'毒蝎'
  };
  const fold=s=>String(s).normalize('NFKC').toLowerCase().replace(/级/g,'');
  const entryLabel=f=>[f.name,title(f),f.origin||'#'+f.id].join(' · ');
  function sourceBar(){
    return `<div class="po-row po-source">
       <div class="po-switch" role="group" aria-label="配置来源">
         ${['personal','corp'].map(k=>actionButton(k,k==='corp'?'军团配置':'个人配置',source===k?'po-active':'',`aria-pressed="${source===k}"`)).join('')}
       </div>
       ${corp()?`<span class="po-sub">来自建制检查和本机导入的 EFT</span>${actionButton('corp-refresh','刷新列表')}${actionButton('import','导入军团 EFT')}`:
       `<select id="po-owner" class="minput" aria-label="个人角色" ${!owner?'disabled':''}>${state.pilots.map(p=>`<option value="${p.id}" ${p.id===owner?'selected':''}>${esc(p.name)}</option>`).join('')||'<option>未添加角色</option>'}</select>
       ${owner?actionButton('sync','读取游戏装配')+actionButton('authorize','授权读取装配'):actionButton('characters','添加角色')}`}
      </div>
      <div class="po-picker">
        <div class="po-field">
          <div class="po-searchbox">
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><circle cx="10.5" cy="10.5" r="6.5"/><path d="M16 16l5 5"/></svg>
            <input id="po-search" role="combobox" aria-label="搜索装配" aria-autocomplete="list" aria-controls="po-results" aria-expanded="false" autocomplete="off" placeholder="${!corp()&&!catalog().length?'先读取游戏装配，再按名称、舰型搜索':'搜索配置名、舰型或编号，可用空格组合关键词'}" value="${esc(picked()?entryLabel(picked()):query)}">
            <span id="po-count" class="po-sub"></span><button type="button" class="po-x" aria-label="清空搜索" data-action="clear-search">×</button>
          </div>
          <div id="po-results" role="listbox" aria-label="匹配配置" hidden></div>
        </div>
        ${actionButton('remove-import','移除副本','po-remove','id="po-remove-import" hidden')}
        ${actionButton('add','＋ 加入待办','primary','id="po-add" disabled')}
      </div>
      <dialog id="po-import"><h2>导入军团配置</h2><p class="po-sub">从游戏内复制一份 EFT 到这里。只存入本机的军团配置列表，不修改游戏或建制数量。</p>
        <textarea id="po-eft" spellcheck="false" aria-label="军团 EFT" placeholder="[舰型, 配置名]&#10;装备&#10;弹药 x20"></textarea>
        <p id="po-import-error" role="alert"></p>
        <div class="actions">${actionButton('cancel-import','取消')}${actionButton('save-import','保存配置','primary')}</div>
      </dialog>`;
  }
  function resetSearch(){query='';choice='';cursor=0;}
  function markCursor(n){
    const box=$('po-results'),input=$('po-search');
    box.querySelector('[aria-selected=true]')?.setAttribute('aria-selected','false');
    cursor=n;
    const row=box.children[n];
    if(!row||!matches.length){input.removeAttribute('aria-activedescendant');return}
    row.setAttribute('aria-selected','true');
    input.setAttribute('aria-activedescendant',row.id);
    if(!box.hidden)row.scrollIntoView({block:'nearest'});
  }
  function filterFits(expand){
    const input=$('po-search'),box=$('po-results');
    const terms=fold(query).trim().split(/\s+/).filter(Boolean);
    matches=catalog().filter(f=>{
      const hay=fold([f.name,f.hull,labels[f.hull]||'',f.origin||'',f.id].join(' '));
      return terms.every(word=>hay.includes(word));
    });
    const f=picked();
    $('po-count').textContent=terms.length?`${matches.length} / ${catalog().length}`:`${catalog().length} 份`;
    $('po-add').disabled=!f?.ready;
    $('po-remove-import').hidden=!(corp()&&choice.startsWith('eft:'));
    input.setAttribute('aria-expanded',String(expand));
    box.hidden=!expand;
    if(!expand){input.removeAttribute('aria-activedescendant');return}
    box.innerHTML=matches.map((x,i)=>`<button type="button" id="po-result-${i}" class="po-result" data-action="pick" data-index="${i}" role="option" aria-selected="false" tabindex="-1" ${x.ready?'':'disabled'}>
      <b>${esc(x.name)}</b><span>${esc(title(x))}</span><small>${esc(x.origin||'#'+x.id)}${x.ready?'':' · 不完整'}</small></button>`).join('')||
      `<div class="po-empty">${catalog().length?'没有匹配的配置，请换个关键词':corp()?'暂无军团配置，可粘贴 EFT 导入':'请先读取该角色的游戏装配'}</div>`;
    markCursor(Math.max(0,matches.findIndex(x=>x===f)));
  }
  function pick(index){
    const f=matches[index];
    if(!f?.ready)return;
    choice=String(f.id);query='';$('po-search').value=entryLabel(f);filterFits(false);
  }
  root.addEventListener('focusin',e=>{
    if(e.target.id==='po-search'){if(choice)e.target.select();filterFits(true)}
    else if(!e.target.closest('.po-field')&&$('po-results')&&!$('po-results').hidden)filterFits(false);
  });
  document.addEventListener('pointerdown',e=>{
    if($('po-results')&&!$('po-results').hidden&&!e.target.closest('.po-field'))filterFits(false);
  });
  root.addEventListener('mousedown',e=>{if(e.target.closest('.po-result'))e.preventDefault()});
  root.addEventListener('input',e=>{
    if(e.target.id!=='po-search')return;
    choice='';query=e.target.value;filterFits(true);
  });
  root.addEventListener('keydown',e=>{
    if(e.target.id!=='po-search'||e.isComposing)return;
    if(e.key==='Escape'||e.key==='Tab'){filterFits(false);return}
    if(!['ArrowDown','ArrowUp','Enter'].includes(e.key))return;
    e.preventDefault();
    if($('po-results').hidden){filterFits(true);return}
    if(e.key==='Enter')pick(cursor);
    else if(matches.length)markCursor((cursor+matches.length+(e.key==='ArrowDown'?1:-1))%matches.length);
  });
  async function runCorp(action,extra={}){
    if(busy)return;
    busy=true;root.inert=true;
    const dialog=$('po-import');
    if(dialog?.open)dialog.querySelectorAll('button').forEach(b=>b.disabled=true);
    try{
      $('po-note').textContent='正在读取军团配置…';
      const next=await api(action,extra);
      error=false;note='';
      if(action==='corp_add'){
        state.tasks=next.tasks;filter='open';selected=next.task_id;
        note='军团配置已加入待办，采购数量默认为 1 艘。';
      }else{
        corporate=next.catalog;
        if(action==='corp_import'){dialog.close();resetSearch();choice=next.selected;note='已保存军团配置，可直接加入待办。'}
        if(action==='corp_remove'){resetSearch();note='已移除导入副本，原有采购待办已保留。'}
        if(!picked())choice='';
      }
      show();
    }catch(e){
      if(dialog?.open){$('po-import-error').textContent=e.message;$('po-note').textContent='';}
      else {error=true;note=e.message;show();}
    }finally{busy=false;root.inert=false;dialog?.querySelectorAll('button').forEach(b=>b.disabled=false)}
  }
  function show(){
    const open=state.tasks.filter(t=>!t.done), done=state.tasks.filter(t=>t.done);
    const visible=filter==='open'?open:done;
    const t=visible.find(x=>x.id===selected)||visible[0];
    selected=t?.id||'';
    const count=open.reduce((sum,x)=>sum+x.qty,0);
    root.innerHTML=`<section class="panel po-bar">
      <div class="po-row"><div><h2>待办采购</h2><div class="po-sub">从个人或军团配置生成采购清单，含船体和随舰物品。</div></div>
        <div class="actions">${actionButton('copy-all','复制全部待购清单','primary',!open.length||open.some(x=>!ready(x))?'disabled title="需要先同步所有待购配置"':'')}</div>
      </div>
      ${sourceBar()}<div id="po-note" role="status" class="${error?'po-error':''}"></div>
    </section>
    <div class="po-body">
      <section class="panel"><div class="po-row po-head"><div class="actions">${actionButton('open',`待购买 ${open.length}`,filter==='open'?'po-active':'')}${actionButton('done',`已完成 ${done.length}`,filter==='done'?'po-active':'')}</div>${filter==='open'?`<span class="po-sub">共 ${count} 艘</span>`:actionButton('clear','清空已完成','',!done.length?'disabled':'')}</div>
      ${visible.map(x=>`<button type="button" class="po-task ${x.id===selected?'po-selected':''}" data-action="select" data-id="${esc(x.id)}"><div class="po-row"><b>${esc(x.fit.name)}</b><span class="po-badge ${ready(x)?'po-ok':''}">${x.done?'已完成':ready(x)?'待购买':'待同步'}</span></div><div class="po-row"><span>${esc(title(x.fit))}</span><strong>× ${x.qty}</strong></div><small>${esc(x.pilot)}</small></button>`).join('')||`<div class="empty">${filter==='open'?'暂无待购配置，请在上方搜索并选择装配':'暂无已完成的采购'}</div>`}
      </section>
      <section class="panel po-detail">${t?detail(t):'<div class="empty">选中一项待办查看采购明细</div>'}</section>
    </div>`;
    $('po-note').textContent=note;
    filterFits(false);
  }
  function detail(t){
    const hint=ready(t)?`${t.corp_key?'加入时间':'上次同步'} ${new Date(t.updated*1000).toLocaleString('zh-CN')} · 含船体，不抵扣库存`:'尚未取得装配，暂不生成购物清单';
    return `<div class="po-row"><div><h2>${esc(t.fit.name)}</h2><div class="po-sub">${esc(title(t.fit))}　/　${esc(t.pilot)}</div></div>
      <label>采购数量 <input class="minput" id="po-qty" type="number" min="1" max="100000" value="${t.qty}" ${t.done?'disabled':''}> 艘</label></div>
      <p class="po-sub">${hint}</p>
      ${ready(t)?`<div class="po-scroll"><table><thead><tr><th>物品 · ${parts(t).length} 种</th><th>每艘</th><th>合计</th></tr></thead><tbody>${parts(t).map((p,i)=>`<tr><td>${esc(p.name)}${!i?' <small>船体</small>':''}</td><td>${p.quantity}</td><td>${p.quantity*t.qty}</td></tr>`).join('')}</tbody></table></div>`:
       `<div class="po-wait"><b>等待匹配「${esc(t.fit.name)}」</b><p>请在 ${esc(t.pilot)} 的个人装配中保存 ${esc(t.fit.hull)} 配置。首次读取需为该角色授权，同名且同舰型的唯一配置将自动关联。</p>
       ${state.pilots.some(x=>x.id===t.owner)?actionButton('sync-task','读取该角色配置')+' '+actionButton('authorize-task','授权该角色','primary'):actionButton('characters','重新添加角色')}</div>`}
      <div class="po-row po-bottom"><div class="actions">${ready(t)?actionButton('copy','复制采购清单','primary')+actionButton('transfer','加入装配助手'):''}${actionButton('toggle',t.done?'恢复待办':'标记已购')}</div>${actionButton('remove','删除','po-remove')}</div>`;
  }
  async function api(action,extra={}){
    const response=await fetch(endpoint,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({action,owner,...extra})});
    const data=await response.json();
    if(!response.ok)throw Error(data.error||'读取失败');
    return data;
  }
  async function run(action,extra={}){
    if(busy)return;
    busy=true;root.inert=true;
    try{
      if($('po-note'))$('po-note').textContent=['sync','catalog'].includes(action)?'正在读取游戏中的个人装配…':'处理中…';
      const next=await api(action,extra);
      if(action==='authorize'){ location.assign(next.url);return; }
      state=next;
      if(state.catalog_owner)owner=state.catalog_owner;
      if(!state.pilots.some(x=>x.id===owner))owner=state.pilots.find(p=>p.id===state.tasks.find(t=>!t.done)?.owner)?.id||state.pilots[0]?.id||0;
      error=!!state.issues.length;
      note=state.issues.join('；');
      if(action==='catalog')note=`已读取 ${state.catalog.length} 份个人装配。`;
      if(action==='sync') {
        note=note||`读取到 ${state.catalog.length} 份个人装配，已核对该角色的待办。`;
      }
      if(action==='add'){filter='open';selected=state.tasks.find(t=>t.owner===owner&&t.fit.fitting_id===extra.fitting_id&&!t.done)?.id;note='已加入待办';}
      if(action==='qty')note='数量已保存';
      show();
    }catch(e){
      error=true;note=e.message;
      if(!state)root.textContent=note;
      else {show();if(action==='sync')$('po-note').textContent=note+' 已保留上次成功同步的数据。';}
    }finally{busy=false;root.inert=false}
  }
  async function loadPersonal(){
    await run('list');
    if(!error&&state?.loaded===false&&owner&&state.tasks.some(t=>t.owner===owner&&ready(t)))await run('catalog');
  }
  root.onchange=e=>{
    if(e.target.id==='po-owner'){resetSearch();owner=Number(e.target.value);state.catalog=[];loadPersonal()}
    if(e.target.id==='po-qty'){
      if(!e.target.value||!e.target.checkValidity()){toast('数量须为 1 到 100000 的整数');show();return}
      run('qty',{id:selected,qty:Number(e.target.value)})
    }
  };
  root.onclick=async e=>{
    if(e.target.id==='po-search'){if(choice)e.target.select();filterFits(true);return}
    const b=e.target.closest('button[data-action]');if(!b||busy)return;
    const action=b.dataset.action,t=state.tasks.find(x=>x.id===selected);
    if(action==='characters')return document.querySelector('[data-view="characters"]').click();
    if(action==='open'||action==='done'){filter=action;show();return}
    if(action==='select'){selected=b.dataset.id;show();return}
    if(action==='sync-task'||action==='authorize-task'){
      source='personal';resetSearch();if(owner!==t.owner){state.catalog=[];owner=t.owner}show();
      return run(action.split('-')[0]);
    }
    if(action==='authorize'||action==='sync')return run(action);
    if(action==='personal'||action==='corp'){
      if(action===source)return;
      source=action;resetSearch();error=false;note='';show();
      if(corp())return runCorp('corp_list');
      return loadPersonal();
    }
    if(action==='corp-refresh')return runCorp('corp_list');
    if(action==='import')return $('po-import').showModal();
    if(action==='cancel-import')return $('po-import').close();
    if(action==='save-import')return runCorp('corp_import',{text:$('po-eft').value});
    if(action==='remove-import'&&picked()&&confirm('移除本机导入的「'+picked().name+'」？已有待办与游戏配置会保留。'))return runCorp('corp_remove',{key:choice});
    if(action==='pick')return pick(Number(b.dataset.index));
    if(action==='clear-search'){resetSearch();$('po-search').value='';$('po-search').focus();filterFits(true);return;}
    if(action==='add'&&picked()?.ready)return corp()?runCorp('corp_add',{key:choice,qty:1}):run('add',{fitting_id:picked().id,qty:1});
    if(action==='toggle')return run('done',{id:t.id,done:!t.done});
    if(action==='remove'&&confirm('只删除本地采购待办「'+t.fit.name+'」？游戏中的装配会保留。'))return run('remove',{id:t.id});
    if(action==='clear'&&confirm('清空本地已完成的采购记录？'))return run('clear_done');
    if(action==='copy'||action==='copy-all'){
      const chosen=action==='copy'?[t]:state.tasks.filter(x=>!x.done);
      if(chosen.some(x=>!ready(x)))return toast('请先同步全部待购装配');
      try{toast(await copyText(list(chosen))?'已复制含船体的采购清单':'复制失败')}catch(err){toast(err.message)}
    }
    if(action==='transfer'&&ready(t)){
      const text=parts(t).map(p=>p.name+' x'+p.quantity).join('\n');
      if([...document.querySelectorAll('.fitblock textarea')].some(el=>el.value===text)&&!confirm('装配助手已有相同清单，仍要再添加一份？'))return;
      addFitBlock(t.fit.name,t.qty,text);
      if(typeof resetFit==='function')resetFit();
      document.querySelector('[data-view="fit"]').click();
      toast('已加入含船体的完整清单，请选择地点计算缺口');
    }
  };
  window.openProcurement=async()=>{
    const back=location.hash.match(/^#procurement-(\d+)$/);
    history.replaceState(null,'','#procurement');
    if(back){source='personal';resetSearch();owner=Number(back[1])}
    if(!state)root.textContent='正在读取本地待办…';
    if(back){
      await run('list');
      if(owner===Number(back[1]))await run('sync');
    }else if(corp()){
      await run('list');
      if(state)await runCorp('corp_list');
    }else await loadPersonal();
  };
  const fromHash=()=>{if(/^#procurement(-\d+)?$/.test(location.hash))document.querySelector('[data-view="procurement"]').click()};
  window.addEventListener('hashchange',fromHash);
  fromHash();
})();
