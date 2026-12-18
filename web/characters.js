(() => {
  'use strict';
  const root = $('view-characters');
  const api = async (path = '', post = false) => {
    const r = await fetch('/api/characters' + path, {method: post ? 'POST' : 'GET', cache:'no-store'});
    const j = await r.json();
    if (!r.ok || j.error) throw Error(j.error || '无法读取角色资产');
    return j;
  };
  let data, owner = 0, place = '', search = '', mode = 'type', order = 'value';
  let page = 0, groups = [], records = [], timer, seq = 0, pending = false;
  const size = 40;
  const n = x => x.toLocaleString('zh-CN');
  const money = x => x.toLocaleString('en-US', {maximumFractionDigits:2});
  const flags = {Hangar:'物品机库',Cargo:'货柜舱',DroneBay:'无人机舱',FleetHangar:'舰队机库',
    ShipHangar:'舰船维护舱',AssetSafety:'资产安全',Deliveries:'交付',FighterBay:'铁骑舰载机舱',
    CapsuleerDeliveries:'个人交付',FuelBay:'燃料舱',SpecializedFuelBay:'燃料舱',SpecializedOreHold:'矿石舱'};
  function slot(flag) {
    const m = flag.match(/^(HiSlot|MedSlot|LoSlot|RigSlot|SubSystemSlot)(\d+)$/);
    return m ? ({HiSlot:'高槽',MedSlot:'中槽',LoSlot:'低槽',RigSlot:'改装件',SubSystemSlot:'子系统'}[m[1]] + (Number(m[2])+1)) : (flags[flag] || flag);
  }
  const estimate = g => g.count === g.missing ? '—' : money(g.value);
  const info = `<details class="ca-info"><summary>授权与估价说明</summary>
    <p>在 <a target="_blank" rel="noreferrer" href="https://developers.eveonline.com/applications">EVE 开发者后台</a> 编辑当前应用，保留原有权限，并勾选
    <code>esi-assets.read_assets.v1</code> 和 <code>esi-universe.read_structures.v1</code>。
    回调地址沿用 <code>http://localhost:18000/auth/callback</code>。</p>
    <p>每次选择一个角色，再次添加同一角色会更新授权。移除只清除本机的个人授权和快照。同步为手动操作，ESI 可能返回缓存数据。没有建筑访问权时会显示地点编号。</p>
    <p>估值按 ESI 市场平均价计算，蓝图复制件和无均价物品不计价。只汇总个人物品，不含钱包、合同或军团机库。</p></details>`;
  function summary(list) {
    let value = 0, missing = 0, qty = 0;
    for (const r of list) {
      qty += r.qty;
      if (r.price > 0) value += r.qty * r.price;
      else missing++;
    }
    return {value, qty, missing, count:list.length};
  }
  const short = s => s.count === s.missing ? '—' : iskShort(s.value);
  function render() {
    const people = data.people;
    if (!people.some(p => p.id === owner)) owner = 0;
    const disabled = data.busy || !!data.warning ? 'disabled' : '';
    const detailsOpen = root.querySelector('details')?.open;
    const focused = document.activeElement?.id === 'ca-query';
    const cursor = focused ? $('ca-query').selectionStart : 0;
    records = people.flatMap(p => p.rows.map(r => {
      const name = p.name || '#' + p.id;
      const label = [r.name, r.copy ? '蓝图复制件' : '', r.label].filter(Boolean).join(' · ');
      const location = [r.path,slot(r.flag)].filter(Boolean).join(' › ');
      const key = [name,label,r.kind,r.item,r.place,r.station,location,r.flag].join(' ').toLowerCase();
      return {...r,owner:p.id,character:name,label,location,key};
    }));
    const all = summary(records);
    function account(p) {
      const s = p.id ? summary(p.rows) : all;
      const time = p.id ? (p.fetched ? fmtTs(p.fetched) : '尚无快照') : `${people.length} 个已添加角色`;
      return `<div class="ca-account ${owner===p.id?'selected':''}">
        <button data-owner="${p.id}" aria-pressed="${p.id===owner}"><b>${esc(p.name || '#' + p.id)}</b>
          <strong title="${estimate(s)} ISK">${short(s)}</strong><small>${time}</small></button>
        ${p.id ? `<div class="ca-controls"><button data-refresh="${p.id}" ${disabled}>同步</button>
          <button data-remove="${p.id}" ${disabled}>移除</button></div>` : ''}
        ${p.error ? `<div class="ca-error">${esc(p.error)}${p.fetched?'。仍显示上次快照':''}</div>` : ''}
      </div>`;
    }
    const locations = new Map(records.filter(r=>!owner || r.owner===owner).map(r=>[String(r.place),r.station]));
    if (!locations.has(place)) place = '';
    const options = [...locations].sort((a,b)=>a[1].localeCompare(b[1],'zh')).map(([id,label])=>
      `<option value="${id}" ${place===id?'selected':''}>${esc(label)}</option>`).join('');
    root.innerHTML = `<div class="ca-heading"><div><h2>角色资产</h2><span>个人物品 · ESI 市场均价估值</span></div>
      <div>${people.length?`<button class="btn" data-refresh="" ${disabled}>${data.busy?'同步中…':'同步全部'}</button>`:''}
      <button class="btn primary" id="ca-add" ${disabled}>${data.configured?'＋ 添加角色':'配置 EVE 应用'}</button></div></div>
      ${data.warning ? `<p class="ca-error">${esc(data.warning)}</p>` : ''}
      ${people.length ? `<div class="ca-layout"><aside>${[{id:0,name:'全部角色'},...people].map(account).join('')}</aside>
      <div class="ca-main"><div id="ca-stats"></div>
      <section class="ca-card">
        <div class="ca-filters"><input type="search" aria-label="搜索资产" id="ca-query" value="${esc(search)}" placeholder="物品、角色、舰船、容器或 ID">
        <select id="ca-place" aria-label="地点"><option value="">全部地点</option>${options}</select>
        <button class="btn" id="ca-reset">重置</button></div>
        <div class="ca-sort"><div>${[['type','按物品'],['place','按地点'],['row','明细']].map(([v,t])=>`<button data-mode="${v}" aria-pressed="${mode===v}">${t}</button>`).join('')}</div>
          <select id="ca-order" aria-label="排序"><option value="value">估值从高到低</option><option value="qty">数量从多到少</option><option value="name">按名称排序</option></select>
        </div><div id="ca-results"></div>
      </section></div></div>` : `<section class="ca-card ca-empty">
        <div class="ca-icon" aria-hidden="true"><svg width="36" height="36" viewBox="0 0 32 32" fill="none" stroke="currentColor" stroke-width="1.5"><path d="M16 2 29 9v14l-13 7-13-7V9Z M3 9l13 7 13-7M16 16v14M10 5l13 7"/></svg></div>
        <h3>集中查看多个角色的资产</h3>
        <p>添加第一个角色后，即可查找散落在各地的物品，查看数量、估值和存放路径。</p>
        <p>在 EVE 应用中启用 <code>esi-assets.read_assets.v1</code> 和建筑读取权限，再点击上方按钮逐个授权。</p></section>`}
      ${info}`;
    if (detailsOpen || !people.length) root.querySelector('details').open = true;
    if (!people.length) return;
    $('ca-order').value = order;
    $('ca-query').oninput = e => { search=e.target.value; page=0; filter(); };
    $('ca-place').onchange = e => { place=e.target.value; page=0; filter(); };
    $('ca-order').onchange = e => { order=e.target.value; page=0; filter(); };
    if (focused) { $('ca-query').focus(); $('ca-query').setSelectionRange(cursor,cursor); }
    filter();
  }
  function filter() {
    const terms = search.trim().toLowerCase().split(/\s+/);
    const rows = records.filter(r=>(!owner || r.owner===owner) && (!place || String(r.place)===place) && terms.every(t=>r.key.includes(t)));
    const stats = summary(rows);
    $('ca-stats').innerHTML = `<div><span>筛选估值 · ISK</span><b title="${estimate(stats)}">${short(stats)}</b><small>${stats.missing ? n(stats.missing)+' 条未计价' : '已计价 '+n(stats.count)+' 条'}</small></div>
      <div><span>物品种类</span><b>${n(new Set(rows.map(r=>r.kind)).size)}</b><small>合计 ${n(stats.qty)} 件</small></div>
      <div><span>存放地点</span><b>${n(new Set(rows.map(r=>r.place)).size)}</b><small>涉及 ${new Set(rows.map(r=>r.owner)).size} 个角色</small></div>`;
    const map = new Map();
    for (const r of rows) {
      const key = mode==='type' ? r.kind+'-'+r.copy : mode==='place' ? r.place : r.owner+'-'+r.item;
      if (!map.has(key)) map.set(key, []);
      map.get(key).push(r);
    }
    groups = Array.from(map.values(), list => {
      const r = list[0];
      const name = mode==='place' ? r.station : mode==='row' ? r.label : r.name + (r.copy?' · 蓝图复制件':'');
      return {list,name,...summary(list)};
    });
    groups.sort((a,b) => (order==='name' ? 0 : b[order]-a[order]) || a.name.localeCompare(b.name,'zh'));
    results();
  }
  const detail = r => `<div class="ca-detail"><div><b>${esc(r.label)}</b><small>${esc(r.character)} · ${esc(r.station)}</small>
    <small>${esc(r.location)} · 类型 #${r.kind}</small></div><span>${n(r.qty)}</span><span>${r.price>0?money(r.price*r.qty):'未计价'}
    <small>${r.price>0?'单价 '+money(r.price):r.copy?'蓝图复制件':'无均价'}</small></span></div>`;
  function expanded(g, limit=60) {
    return g.list.slice(0,limit).map(detail).join('') + (g.count>limit?`<button class="ca-more" data-more="${limit}">继续显示 · 剩余 ${n(g.count-limit)} 条</button>`:'');
  }
  function results() {
    page=Math.max(0,Math.min(page,Math.ceil(groups.length/size)-1));
    if (!groups.length) {
      $('ca-results').innerHTML = `<p class="ca-none">${data.busy?'正在同步角色资产…':records.length?'没有匹配的物品，请调整筛选条件。':'尚无资产记录，请检查角色同步状态。'}</p>`;
      return;
    }
    $('ca-results').innerHTML = `<div class="ca-columns"><span>${mode==='place'?'地点':'物品'} · ${n(groups.length)} ${mode==='row'?'条':'组'}</span><span>数量</span><span>估值 · ISK</span></div>` +
      groups.slice(page*size,(page+1)*size).map((g,i)=>{
        if (mode==='row') return detail(g.list[0]);
        const id = i + page*size;
        return `<button class="ca-group" data-group="${id}" aria-expanded="false">
          <span><b>${esc(g.name)}</b><small>${n(g.count)} 条 · ${new Set(g.list.map(r=>r.owner)).size} 个角色 · ${mode==='type'?new Set(g.list.map(r=>r.place)).size+' 个地点':new Set(g.list.map(r=>r.kind)).size+' 种物品'}</small></span>
          <span>${n(g.qty)}</span><span>${estimate(g)}${g.missing?`<small>${g.missing} 条未计价</small>`:''}</span></button>
          <div class="ca-expanded" data-id="${id}" hidden></div>`;
      }).join('') + (groups.length>size?`<div class="ca-pager"><button class="btn" data-page="-1" ${!page?'disabled':''}>上一页</button>
        ${page+1} / ${Math.ceil(groups.length/size)} <button class="btn" data-page="1" ${(page+1)*size>=groups.length?'disabled':''}>下一页</button></div>`:'');
  }
  async function load(poll = false) {
    clearTimeout(timer);
    if (root.style.display==='none') return;
    const ticket=++seq;
    try {
      let next=await api(poll?'?status=1':'');
      if (ticket!==seq) return;
      if (poll && (next.revision!==data.revision || next.busy!==data.busy || next.configured!==data.configured)) next=await api();
      if (ticket!==seq || root.style.display==='none') return;
      if (next.people) { data=next; render(); }
      timer=setTimeout(()=>load(true), data.busy?1500:12000);
    } catch (err) {
      if (ticket!==seq) return;
      if (!data) root.innerHTML='<p class="ca-error">加载失败，正在重试…</p>';
      toast(err.message); timer=setTimeout(()=>load(),5000);
    }
  }
  window.startCharacter = async () => {
    try { location.href=(await api('/start',true)).url; }
    catch (err) { toast(err.message); await load(); }
  };
  root.onclick = async e=>{
    const b=e.target.closest('button');
    if (!b || b.disabled) return;
    const d=b.dataset;
    if (b.id==='ca-add') {
      if (!data.configured) return showSetup();
      b.disabled=true;
      return window.startCharacter();
    }
    if ('owner' in d) { owner=Number(d.owner); place=''; page=0; render(); }
    if ('mode' in d) { mode=d.mode; page=0; render(); }
    if ('page' in d) { page+=Number(d.page); results(); $('ca-results').scrollIntoView({block:'start'}); }
    if ('group' in d) {
      const container=b.nextElementSibling;
      container.hidden=!container.hidden;
      b.setAttribute('aria-expanded',String(!container.hidden));
      if (!container.hidden) container.innerHTML=expanded(groups[d.group]);
    }
    if ('more' in d) {
      const box=b.parentElement;
      box.innerHTML=expanded(groups[box.dataset.id],Number(d.more)+60);
    }
    if (b.id==='ca-reset') { owner=page=0; search=place=''; order='value'; mode='type'; render(); }
    if (('refresh' in d || 'remove' in d) && !pending) {
      if (d.remove && !confirm(`移除 ${data.people.find(p=>p.id===Number(d.remove)).name} 的本机授权与个人资产快照？游戏中的资产不受影响。`)) return;
      pending=true; b.disabled=true;
      try {
        await api(d.remove?'/remove?id='+d.remove:'/refresh'+(d.refresh?'?id='+d.refresh:''),true);
        await load();
      } catch (err) { toast(err.message); }
      finally { pending=false; b.disabled=false; }
    }
  };
  window.openCharacters=()=>{
    if (location.hash!=='#characters') history.replaceState(null,'','#characters');
    if (!data) root.textContent='正在读取本地角色资产…';
    load();
  };
  function fromHash() {
    if (location.hash==='#characters') document.querySelector('[data-view="characters"]').click();
  }
  window.addEventListener('hashchange',fromHash);
  fromHash();
})();
