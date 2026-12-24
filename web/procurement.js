'use strict';
(function(){
  const root=$('view-procurement'), endpoint='/api/characters/procurement';
  let state, owner=0, busy=false, filter='open', selected='', note='', error=false;
  const actionButton=(action,label,css='',extra='')=>`<button type="button" class="btn ${css}" data-action="${action}" ${extra}>${label}</button>`;
  const ready=t=>!!t.updated && t.fit.items.length>0;
  const title=f=>f.hull==='Curse'?'诅咒 · Curse':f.hull;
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
  function show(){
    const open=state.tasks.filter(t=>!t.done), done=state.tasks.filter(t=>t.done);
    const visible=filter==='open'?open:done;
    const t=visible.find(x=>x.id===selected)||visible[0];
    selected=t?.id||'';
    const count=open.reduce((sum,x)=>sum+x.qty,0);
    root.innerHTML=`<section class="panel po-bar">
      <div class="po-row"><div><h2>待办采购</h2><div class="po-sub">从游戏内个人装配生成采购清单，含船体和随舰物品。</div></div>
        <div class="actions">${actionButton('copy-all','复制全部待购清单','primary',!open.length||open.some(x=>!ready(x))?'disabled title="需要先同步所有待购配置"':'')}</div>
      </div>
      <div class="po-row po-source">
       <label>个人角色 <select id="po-owner" class="minput" ${!owner?'disabled':''}>${state.pilots.map(p=>`<option value="${p.id}" ${p.id===owner?'selected':''}>${esc(p.name)}</option>`).join('')||'<option>未添加角色</option>'}</select></label>
       ${owner?actionButton('sync','读取游戏装配','',!owner?'disabled':'')+actionButton('authorize','授权读取装配'):actionButton('characters','添加角色')}
       ${state.catalog.length?`<select class="minput" id="po-fit" aria-label="游戏内装配">${state.catalog.map(f=>`<option value="${f.id}" ${!f.ready?'disabled':''}>${esc(f.name)} · ${esc(title(f))} #${f.id}${f.ready?'':'（不完整）'}</option>`).join('')}</select>${actionButton('add','＋ 加入待办','primary')}`:''}
      </div><div id="po-note" role="status" class="${error?'po-error':''}"></div>
    </section>
    <div class="po-body">
      <section class="panel"><div class="po-row po-head"><div class="actions">${actionButton('open',`待购买 ${open.length}`,filter==='open'?'po-active':'')}${actionButton('done',`已完成 ${done.length}`,filter==='done'?'po-active':'')}</div>${filter==='open'?`<span class="po-sub">共 ${count} 艘</span>`:actionButton('clear','清空已完成','',!done.length?'disabled':'')}</div>
      ${visible.map(x=>`<button type="button" class="po-task ${x.id===selected?'po-selected':''}" data-action="select" data-id="${esc(x.id)}"><div class="po-row"><b>${esc(x.fit.name)}</b><span class="po-badge ${ready(x)?'po-ok':''}">${x.done?'已完成':ready(x)?'待购买':'待同步'}</span></div><div class="po-row"><span>${esc(title(x.fit))}</span><strong>× ${x.qty}</strong></div><small>${esc(x.pilot)}</small></button>`).join('')||`<div class="empty">${filter==='open'?'暂无待购配置，可从上方读取游戏装配':'暂无已完成的采购'}</div>`}
      </section>
      <section class="panel po-detail">${t?detail(t):'<div class="empty">选中一项待办查看采购明细</div>'}</section>
    </div>`;
    $('po-note').textContent=note;
  }
  function detail(t){
    const hint=ready(t)?`上次同步 ${new Date(t.updated*1000).toLocaleString('zh-CN')} · 含船体，不抵扣库存`:'尚未取得装配，暂不生成购物清单';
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
      if($('po-note'))$('po-note').textContent=action==='sync'?'正在读取游戏中的个人装配…':'处理中…';
      const next=await api(action,extra);
      if(action==='authorize'){ location.assign(next.url);return; }
      state=next;
      if(!state.pilots.some(x=>x.id===owner))owner=state.pilots.find(p=>p.id===state.tasks.find(t=>!t.done)?.owner)?.id||state.pilots[0]?.id||0;
      error=!!state.issues.length;
      note=state.issues.join('；');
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
  root.onchange=e=>{
    if(e.target.id==='po-owner'){owner=Number(e.target.value);state.catalog=[];run('list')}
    if(e.target.id==='po-qty'){
      if(!e.target.value||!e.target.checkValidity()){toast('数量须为 1 到 100000 的整数');show();return}
      run('qty',{id:selected,qty:Number(e.target.value)})
    }
  };
  root.onclick=async e=>{
    const b=e.target.closest('button[data-action]');if(!b||busy)return;
    const action=b.dataset.action,t=state.tasks.find(x=>x.id===selected);
    if(action==='characters')return document.querySelector('[data-view="characters"]').click();
    if(action==='open'||action==='done'){filter=action;show();return}
    if(action==='select'){selected=b.dataset.id;show();return}
    if(action==='sync-task'||action==='authorize-task'){
      if(owner!==t.owner){state.catalog=[];owner=t.owner;show()}
      return run(action.split('-')[0]);
    }
    if(action==='authorize'||action==='sync')return run(action);
    if(action==='add')return run('add',{fitting_id:Number($('po-fit').value),qty:1});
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
    if(back)owner=Number(back[1]);
    if(!state)root.textContent='正在读取本地待办…';
    await run('list');
    if(back&&owner===Number(back[1]))await run('sync');
  };
  const fromHash=()=>{if(/^#procurement(-\d+)?$/.test(location.hash))document.querySelector('[data-view="procurement"]').click()};
  window.addEventListener('hashchange',fromHash);
  fromHash();
})();
