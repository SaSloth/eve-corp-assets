'use strict';
(() => {
const grades=['空','低','中','高'], attributes=['','感知','记忆','毅力','智力','魅力','套装强化'];
// Percent and flat sensor modifiers are separate dogma groups. Apply additions before percent.
function measure(parts, sensor=20) {
  const mult = fixed => parts.reduce((m,p)=>p && p.fixed===fixed ? m*p.mult:m,1);
  const factor=mult(false), flat=mult(true)*parts.reduce((n,p)=>n+(p?.fixed?p.base:0),0);
  let product=1, penalty=1;
  for(const p of parts) if(p && !p.fixed) {
    product*=1+p.base*factor/100;
    penalty*=1+(p.penalty||0)*factor/100;
  }
  const points=parts.some(p=>p?.family==='Wedge');
  const value=points?flat:((1+flat/sensor)*product-1)*100;
  return {value, gain:Math.abs(value), penalty:(penalty-1)*100};
}
function optimize(items,{budget=Infinity,empty=false,sensor=20,skill=5,locked={}}={}) {
  const slots=Array.from({length:6},(_,j)=>{
    const choices=items.filter(p=>p.slot===j+1 && p.price>0 && p.skill<=skill);
    if(empty) choices.push(null);
    return locked[j+1]===undefined ? choices : choices.filter(p=>(p?.id||0)===locked[j+1]);
  });
  const parts=[], rows=[];
  function walk(k,cost){
    if(k===6){
      if(!cost)return;
      const effect=measure(parts,sensor);
      if(effect.gain>0)rows.push({...effect,cost,parts:parts.slice(),ratio:effect.gain*1e8/cost});
      return;
    }
    for(const p of slots[k]){
      const next=cost+(p?.price||0);
      if(next<=budget){parts[k]=p;walk(k+1,next);}
    }
  }
  walk(0,0);
  rows.sort((a,b)=>a.cost-b.cost||b.gain-a.gain);
  const curve=[];
  for(const r of rows) if(!curve.length||r.gain>curve.at(-1).gain+1e-10) curve.push(r);
  const best=curve.reduce((a,b)=>!a||a.ratio<b.ratio?b:a,null);
  const max=curve.at(-1);
  // Largest normalized distance above the line from cheapest to strongest.
  const first=curve[0];
  const score=r=>(r.gain-first.gain)/(max.gain-first.gain||1)-(r.cost-first.cost)/(max.cost-first.cost||1);
  const knee=curve.reduce((a,b)=>!a||score(a)<score(b)?b:a,best);
  return {count:rows.length,curve,best,max,knee};
}
function alternatives(items,plus,skill=5) {
  return items.filter(p=>p.pure&&p.learn===plus).sort((a,b)=>a.slot-b.slot).map(ref=>{
    const matches=items.filter(p=>!p.pure && p.slot===ref.slot && p.learn>=plus && p.skill<=skill &&
      p.price>0 && p.price<ref.price).sort((a,b)=>a.price-b.price||b.learn-a.learn);
    return {ref,matches};
  });
}
if(typeof module!=='undefined'){module.exports={measure,optimize,alternatives};return;}
const root=$('view-implants'), money=x=>x>0?iskFull(x):'无卖单';
let catalog,book,loading=false,loaded=false,override={},locked={},selected;
const input=(id)=>Number($(id).value);
function shell(){
  root.innerHTML=`
    <div class="ip-row"><div><h2>脑插实验室</h2><small id="ip-source">正在读取市场价格…</small></div>
      <div class="actions"><label>脑控学 <select id="ip-skill">${[1,2,3,4,5].map(n=>'<option '+(n===5?'selected':'')+'>'+n+'</option>').join('')}</select></label>
      <button class="btn" id="ip-refresh">刷新卖价</button></div></div>
    <div id="ip-warning"></div>
    <div class="ip-row ip-switch"><div><button class="btn" id="ip-mix">套装混配</button> <button class="btn" id="ip-learn">学习插平替</button></div></div>
    <section id="ip-a">
      <div class="panel ip-row ip-controls">
      <label>套装系列<select id="ip-family">${Object.entries(catalog.families).sort((a,b)=>a[1].name.localeCompare(b[1].name,'zh-CN')).map(([k,f])=>'<option value="'+k+'">'+esc(f.name)+' · '+k+'</option>').join('')}</select></label>
      <label>预算上限 · 亿 ISK<input id="ip-budget" type="number" min="0" step=".1" placeholder="不限"></label>
      <label id="ip-base-label">基础感应强度<input id="ip-base" type="number" min="1" value="20"></label>
      <label>配装规则<select id="ip-empty"><option value="0">装满六槽</option><option value="1">允许空槽</option></select></label>
      <label>推荐依据<select id="ip-goal"><option value="best">每亿提升最多</option><option value="knee">曲线拐点</option><option value="max">预算内最高提升</option></select></label>
      </div>
      <div id="ip-plot"></div>
      <details class="panel ip-detail"><summary>锁定槽位与调整单价 · ISK</summary><div id="ip-editor"></div></details>
      <p class="ip-note">同系列各槽倍率相乘后，分别放大各件基础效果并复合计算。降幅按绝对值衡量。曲线仅保留没有更便宜且效果相同或更好的方案。拐点按归一化后偏离首尾连线的最大值选取。缺价不当作免费。</p>
    </section>
    <section id="ip-b" hidden>
      <div class="panel ip-detail"><div class="ip-row"><h2>相同槽位，学习属性不低于目标</h2><label>学习属性 <select id="ip-plus">${[1,2,3,4,5].map(n=>'<option value="'+n+'">+'+n+'</option>').join('')}</select></label></div><div id="ip-alt"></div></div>
      <p class="ip-note">按纯学习插最低卖价筛选更便宜的带额外效果植入体，按槽位列出。门槛以候选物品的脑控学需求为准。技能和克隆状态请在购买前核对。</p>
    </section>`;
  $('ip-family').value='Snake';$('ip-plus').value='3';
  const mode=learning=>{
    $('ip-a').hidden=learning;$('ip-b').hidden=!learning;
    $('ip-mix').classList.toggle('primary',!learning);$('ip-learn').classList.toggle('primary',learning);
  };
  mode(false);$('ip-mix').onclick=()=>mode(false);$('ip-learn').onclick=()=>mode(true);
  $('ip-refresh').onclick=()=>load(true);
  for(const id of ['family','budget','base','empty','goal','skill','plus']) $('ip-'+id).onchange=()=>{
    if(['family','empty'].includes(id))locked={};
    render();
  };
}
function render(){
  const family=$('ip-family').value, def=catalog.families[family], skill=input('ip-skill');
  const items=catalog.items.map(p=>({...p,price:override[p.id]??book.prices[p.id]?.sell_min??0}));
  const set=items.filter(p=>p.family===family), points=family==='Wedge', unit=points?' 点':'%';
  const sensor=set.some(p=>p.fixed)&&!points;
  $('ip-base-label').hidden=!sensor;
  const empty=!!input('ip-empty'), budget=input('ip-budget'), base=input('ip-base');
  const data=optimize(set,{skill,empty,locked,budget:budget?budget*1e8:Infinity,sensor:sensor?Math.max(1,base):20});
  const b=data[$('ip-goal').value], curve=data.curve;
  const num=n=>n.toFixed(3).replace(/\.?0+$/,'');
  const effect=r=>(r.value>0?'+':'')+num(r.value)+unit;
  const missing=set.filter(p=>!(p.price>0)).length;
  const hint=(missing?missing+' 件缺价 · ':'')+(Object.keys(override).length?'已使用手动价格 · ':'')+(sensor?'低级固定点数按基础感应强度折算 · ':'');
  $('ip-plot').innerHTML=`<div class="ip-row"><h2>${esc(def.name)} · ${esc(def.effect)}</h2><small>${hint}${data.count.toLocaleString()} 种可行配置 · ${curve.length} 个有效点</small></div>`;
  if(b){
    const first=curve[0], last=curve.at(-1);
    const gainSpan=last.gain-first.gain||first.gain, costSpan=last.cost-first.cost||first.cost;
    const x=r=>56+512*(r.gain-first.gain)/gainSpan;
    const y=r=>239-204*(r.cost-first.cost)/costSpan;
    const path=curve.map(r=>x(r)+','+y(r)).join(' ');
    const ticks=Array.from({length:5},(_,j)=>{
      const t=j/4, py=239-t*204,px=56+t*512;
      const gain=first.gain+gainSpan*t;
      const price=(first.cost+costSpan*t)/1e8;
      return `<path d="M56 ${py}H568" stroke="var(--line)"/><text x="47" y="${py+4}" text-anchor="end">${price.toFixed(2)}</text><text x="${px}" y="260" text-anchor="middle">${gain.toFixed(2)}</text>`;
    }).join('');
    $('ip-plot').insertAdjacentHTML('beforeend',`<div class="ip-grid"><section class="panel ip-detail">
      <div class="ip-row"><b>总价 · 亿 ISK</b><small>点击曲线查看对应混装</small></div>
      <svg viewBox="0 0 610 284" id="ip-svg" role="img" aria-label="横轴为提升幅度（${unit}），纵轴为总价（亿 ISK）">
      <defs><linearGradient id="ip-fill" x2="0" y2="1"><stop stop-color="var(--accent)" stop-opacity=".23"/><stop offset="1" stop-color="var(--accent)" stop-opacity="0"/></linearGradient></defs>
      ${ticks}<polygon points="56,239 ${path} ${x(curve.at(-1))},239" fill="url(#ip-fill)"/>
      <polyline points="${path}" fill="none" stroke="var(--accent)" stroke-width="2.2"/>
      ${curve.map((r,i)=>`<circle data-i="${i}" cx="${x(r)}" cy="${y(r)}" r="4" fill="var(--accent)"><title>${money(r.cost)} ISK · ${effect(r)}</title></circle>`).join('')}
      <circle id="ip-focus" r="7" stroke="var(--bg)" stroke-width="2" fill="var(--up)" pointer-events="none"/>
      <text x="312" y="281" text-anchor="middle">提升幅度 · ${unit}</text></svg>
      <div class="ip-row">${[['best','性价比最高'],['knee','曲线拐点'],['max','最大提升']].map(([k,title])=>`<button class="btn" data-point="${curve.indexOf(data[k])}">${title} · ${effect(data[k])}</button>`).join('')}</div>
      </section><section class="panel ip-detail" id="ip-parts"></section></div>`);
    function pick(r){
      selected=r;
      $('ip-focus').setAttribute('cx',x(r));$('ip-focus').setAttribute('cy',y(r));
      $('ip-parts').innerHTML=`<div class="ip-row"><b>${r===b?'推荐配置':'所选配置'}</b><button class="btn" id="ip-copy">复制采购清单</button></div>
      <div class="ip-row ip-stats"><strong>${effect(r)}</strong><div>${money(r.cost)} ISK<br><small>每亿提升 ${num(r.ratio)} ${points?'点':'个百分点'}</small></div></div>
      ${r.parts.map((p,j)=>`<div class="ip-piece"><span>0${j+1}</span><div title="${p?esc(p.en):''}">${p?esc(p.name):'留空'}<br><small>${p?(p.learn?attributes[p.slot]+' +'+p.learn:'套装 ×'+p.mult)+' · 脑控 '+p.skill:''}</small></div><b>${p?money(p.price):'—'}</b></div>`).join('')}
      ${r.penalty?'<small>每周期伤害叠增惩罚 '+num(r.penalty)+'%</small>':''}`;
      $('ip-copy').onclick=async()=>toast(await copyText(selected.parts.filter(Boolean).map(p=>p.name+' 1').join('\n'))?'采购清单已复制':'复制失败');
    }
    pick(b);
    $('ip-svg').onclick=e=>{
      const pos=new DOMPoint(e.clientX,e.clientY).matrixTransform($('ip-svg').getScreenCTM().inverse());
      const dist=r=>Math.hypot(x(r)-pos.x,y(r)-pos.y);
      pick(curve.reduce((a,c)=>dist(a)<dist(c)?a:c));
    };
    root.querySelectorAll('[data-point]').forEach(el=>el.onclick=()=>pick(curve[+el.dataset.point]));
  }else $('ip-plot').insertAdjacentHTML('beforeend','<div class="panel ip-detail">没有符合条件的配置。请核对预算、脑控学等级和缺价槽位，或允许空槽。</div>');
  $('ip-editor').innerHTML=Array.from({length:6},(_,j)=>{
    const list=set.filter(p=>p.slot===j+1).sort((a,b)=>a.grade-b.grade);
    return `<div class="ip-row ip-edit"><label>槽位 0${j+1}<select data-lock="${j+1}"><option value="">自动</option>${(empty?['<option value="0">留空</option>']:[]).join('')}${list.map(p=>'<option value="'+p.id+'">'+grades[p.grade]+'级 · 脑控 '+p.skill+'</option>').join('')}</select></label>${list.map(p=>`<label>${grades[p.grade]}级<input type="number" min="0" data-price="${p.id}" value="${override[p.id]??''}" placeholder="${money(p.price)}"></label>`).join('')}</div>`;
  }).join('')+'<button class="btn" id="ip-reset">清除锁定与手动价格</button>';
  root.querySelectorAll('[data-lock]').forEach(el=>{const k=el.dataset.lock;el.value=locked[k]??'';el.onchange=()=>{if(el.value==='')delete locked[k];else locked[k]=+el.value;render()};});
  root.querySelectorAll('[data-price]').forEach(el=>el.onchange=()=>{if(+el.value>0)override[el.dataset.price]=+el.value;else delete override[el.dataset.price];render()});
  $('ip-reset').onclick=()=>{locked={};override={};render()};
  const alt=alternatives(items,input('ip-plus'),skill);
  $('ip-alt').innerHTML=alt.map(({ref,matches})=>`<div class="ip-alt-row"><div><b>0${ref.slot} · ${attributes[ref.slot]}</b><p>${esc(ref.name)}<br>${money(ref.price)}</p></div><div>${matches.length?matches.slice(0,3).map(p=>`<div class="ip-row"><div>${esc(p.name)} · +${p.learn}<br><small>${esc(p.extra||catalog.families[p.family].effect)} · 脑控 ${p.skill}</small></div><div>${money(p.price)} ISK<br><em>省 ${money(ref.price-p.price)} · ${((1-p.price/ref.price)*100).toFixed(1)}%</em></div></div>`).join(''):ref.price?'有报价的候选中暂无更便宜的选择':'纯学习插缺价，无法比较'}</div></div>`).join('');
}
async function load(force){
  if(loading)return;
  loading=true;
  try{
    if(!catalog){catalog=await (await fetch('/implants.json')).json();shell()}
    $('ip-refresh').disabled=true;$('ip-source').textContent='正在更新区域最低卖价…';
    const res=await fetch('/api/implants'+(force?'?refresh=1':''),{cache:'no-store'});
    if(!res.ok)throw Error('报价请求失败');
    const data=await res.json(); book=data.book;
    $('ip-warning').textContent=data.warning+(data.warning?(book.fetched_at?'，沿用此前缓存':'，可展开手动填写价格'):'');
    $('ip-source').textContent='区域 '+(book.region_id===10000002?'伏尔戈星域 / The Forge':book.region_id)+' · 最低卖单，非单一空间站 · '+fmtTs(book.fetched_at)+' · SDE '+catalog.build;
    render();loaded=true;
  }catch(e){
    if($('ip-source'))$('ip-source').textContent='载入失败，请重试 · '+e.message;
    else root.textContent='脑插目录读取失败，请重新打开此页';
  }finally{loading=false;if($('ip-refresh'))$('ip-refresh').disabled=false;}
}
window.openImplants=()=>{if(!loaded||!book||Date.now()/1000-book.fetched_at>=900)load(false)};
})();
