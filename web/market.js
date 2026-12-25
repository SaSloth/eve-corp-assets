'use strict';
const StockMath=(()=>{
  const defaults={budget:5e9,freight:1000,margin:false,markup:10,broker:1,accounting:0,scale:10,low:100,lowMark:20,slots:305,rows:{}};
  const sum=(a,f)=>a.reduce((n,x)=>n+f(x),0);
  const cap=s=>5+4*(s[3443]||0)+8*(s[3444]||0)+16*(s[16596]||0)+32*(s[18580]||0);
  function training(n,skills={}){
    if(n>305)return null;
    const sp=[0,250,1415,8000,45255,256000], ids=[3443,3444,16596,18580,16598],ranks=[1,2,4,6,3];
    let best;
    for(let t=0;t<=5;t++)for(let r=0;r<=5;r++)for(let w=0;w<=5;w++)for(let y=0;y<=5;y++){
      if((r&&t<2)||(w&&r<5)||(y&&w<5))continue;
      const lv=[t,r,w,y,y?4:w?2:0].map((l,i)=>Math.max(l,skills[ids[i]]||0));
      const limit=5+4*lv[0]+8*lv[1]+16*lv[2]+32*lv[3];
      if(limit<n)continue;
      const points=sum(ids,(id)=>{const i=ids.indexOf(id);return ranks[i]*(sp[lv[i]]-sp[skills[id]||0])});
      if(!best||points<best.points)best={lv,limit,points};
    }
    return best;
  }
  function tick(p){
    if(!(p>0))return 0;
    const step=10**Math.max(-2,Math.floor(Math.log10(p))-3);
    return Math.round(Math.ceil(p/step-1e-9)*step*100)/100;
  }
  function buy(levels,qty){
    let left=qty,cost=0,top=0;
    for(const [p,v] of levels){
      if(!left)break;
      const n=Math.min(v,left);
      cost+=n*p;left-=n;top=p;
    }
    return {qty:qty-left,cost,top};
  }
  function plan(data,input={},time=Date.now()/1000){
    const cfg={...defaults,...input},live=data.record?.live||{},skills=live.skills,orders=live.orders,market=live.market;
    const verified=!!(market&&orders&&skills&&Array.isArray(live.trades)&&live.station?.name&&live.station.type===35833&&time-live.at<1200&&time>=live.at-60);
    const limit=skills?cap(skills):cfg.slots,occupied=orders?.count||0;
    const account=skills?(skills[16622]||0):cfg.accounting,tax=.075*(1-.11*account),broker=cfg.broker/100;
    const groups=new Map(),trades=new Map();
    for(const x of data.items){
      if(!groups.has(x.key))groups.set(x.key,[]);
      groups.get(x.key).push(x);
    }
    for(const t of live.trades||[]){
      const age=time-Date.parse(t.date)/1000;
      if(!Number.isFinite(age)||age>30*86400||age< -120)continue;
      if(!trades.has(t.id))trades.set(t.id,{sold:0,week:0,sales:0,bought:0,paid:0});
      const a=trades.get(t.id);
      if(t.buy){a.bought+=t.qty;a.paid+=t.qty*t.price}
      else{a.sold+=t.qty;a.sales+=t.qty*t.price;if(age<=7*86400)a.week+=t.qty}
    }
    const rows=[];
    for(const [key,group] of groups){
      const price=x=>data.quotes[x.id]?.levels?.[0]?.[0]||Infinity;
      group.sort((a,b)=>price(a)-price(b)||a.id-b.id);
      const item=group[0],over=cfg.rows[key]||{};
      const managed=group.find(x=>cfg.rows[key]?.holdingId===x.id&&over.carry>0)||group.find(x=>orders?.sell[x.id]?.qty);
      const x=managed||item, quote=data.quotes[x.id],levels=quote?.levels||[],p=levels[0]?.[0]||0;
      const uses=group.flatMap(z=>z.uses.map(u=>({...u,name:z.en})));
      const demand=sum(uses,u=>u.count*u.qty);
      const base=demand||x.lot;
      const batch=demand?(cfg.scale&&Math.max(...uses.map(u=>u.qty),Math.ceil(demand*cfg.scale/100))):Math.ceil(x.lot*cfg.low/100);
      const goal=over.goal??batch;
      const mine=sum(group,z=>orders?.sell[z.id]?.qty||0);
      const marketQty=sum(group,z=>market?.[z.id]?.qty||0);
      const others=sum(group,z=>Math.max(0,(market?.[z.id]?.qty||0)-(orders?.sell[z.id]?.qty||0)));
      const minMarket=Math.min(...group.map(z=>market?.[z.id]?.price||Infinity));
      const sold=sum(group,z=>trades.get(z.id)?.sold||0),week=sum(group,z=>trades.get(z.id)?.week||0);
      const sales=sum(group,z=>trades.get(z.id)?.sales||0);
      const actual=trades.get(x.id),paid=actual?.bought?actual.paid/actual.bought:0;
      const listed=orders?.sell[x.id]?.price||0;
      const stock=over.carry||0;
      const short=Math.max(0,goal-mine-stock);
      const warn=(mine>0||sold>0)&&goal>0&&mine<=goal*cfg.lowMark/100;
      const freight=x.volume*cfg.freight;
      const suggest=unit=>unit>0?tick((unit+freight)*(cfg.margin?1/(1-cfg.markup/100):1+cfg.markup/100)):0;
      const fees=(amt)=>Math.max(100,amt*broker);
      function lot(n){
        const b=buy(levels,n);
        const ask=suggest(b.cost/b.qty),revenue=b.qty*ask,haul=freight*b.qty,fee=b.qty?fees(revenue):0;
        return {...b,ask,haul,fee,total:b.cost+haul+fee,net:revenue*(1-tax)-fee-haul-b.cost};
      }
      const cost=over.cost||paid||over.estimate||p;
      const ask=suggest(stock||mine?cost:p);
      const floor=(unit,n)=>tick(Math.max((unit+freight)/(1-tax-broker),(unit+freight+100/Math.max(n,1))/(1-tax)));
      const gross=lot(base),target=lot(goal);
      const risk=!!listed&&cost>0&&listed<floor(cost,mine);
      const fresh=group.every(z=>data.quotes[z.id]&&time-data.quotes[z.id].at<=3600);
      let reason='',candidate=lot(short);
      if(over.skip||!goal)reason='已排除';
      else if(stock)reason=over.arrived?'待上架':'在途';
      else if(others>0)reason='市场已有';
      else if(!short)reason='已铺足';
      else if(!p)reason=quote?'吉他无货':'缺报价';
      else if(managed&&managed.id!==item.id)reason='已有等效品';
      else if(!fresh)reason='报价过期';
      else if(risk)reason='在售低于成本';
      else if(!candidate.qty||candidate.net<=0){
        // Only buy price levels whose incremental proceeds cover costs.
        const safe=sum(levels,([v,q])=>v+freight<suggest(p)*(1-tax-broker)?q:0);
        candidate=lot(Math.min(short,safe));
        if(!candidate.qty||candidate.net<=0)reason='亏损拦截';
      }
      const carryNet=stock?(ask*(1-tax)-cost-freight)*stock-fees(ask*stock):0;
      const row={...x,key,variants:group,uses,demand,goal,base,gross,target,over,mine,others,marketQty,minMarket,week,sold,sales,paid,listed,stock,short,warn,
        p,freight,ask,cost,carryNet,low:floor(cost,stock||mine||goal),buyFloor:p?floor(p,goal):0,risk,reason,candidate,priceLot:lot,fresh,quoteAt:quote?.at||0};
      rows.push(row);
    }
    const full=rows.filter(r=>r.fresh&&r.p&&r.gross.qty===r.base);
    const eligible=rows.filter(r=>!r.reason);
    // First secure one useful lot for as many distinct types as possible, then deepen stock.
    for(const r of eligible){
      const initial=Math.min(r.candidate.qty,Math.max(1,...r.uses.map(u=>u.qty),r.demand?1:r.lot));
      const small=r.priceLot(initial);
      r.seed=small.net>0?small:r.candidate;
    }
    eligible.sort((a,b)=>Number(!!b.demand)-Number(!!a.demand)||a.seed.total-b.seed.total);
    const reserved=sum(rows,r=>(r.stock+r.mine)*(r.cost+r.freight));
    const held=rows.filter(r=>r.stock).length;
    let remaining=Math.max(0,cfg.budget-reserved),slots=Math.max(0,limit-occupied-held),used=0;
    for(const r of eligible){
      if(used>=slots){r.reason='槽位不足';continue}
      if(r.seed.total>remaining){r.reason='预算不足';continue}
      r.purchase=r.seed;remaining-=r.seed.total;used++;
    }
    for(const r of eligible.filter(r=>r.purchase)){
      const extra=r.candidate.total-r.purchase.total;
      if(extra<=remaining){remaining-=extra;r.purchase=r.candidate}
      r.reason=r.purchase.qty<r.short?'部分补货':'计划采购';
    }
    const chosen=rows.filter(r=>r.purchase);
    for(const r of chosen){
      const b=r.purchase;
      b.floor=tick(Math.max((b.cost+b.haul+100)/b.qty/(1-tax),(b.cost+b.haul)/b.qty/(1-tax-broker)));
    }
    rows.sort((a,b)=>Number(b.warn)-Number(a.warn)||Number(!!b.demand)-Number(!!a.demand)||Number(!!b.purchase)-Number(!!a.purchase)||a.en.localeCompare(b.en));
    const allNeed=rows.length+occupied-rows.filter(r=>r.mine>0).length;
    return {rows,chosen,reserved,held,verified,live,limit,occupied,slots,used,account,tax,broker,cfg,allNeed,training:training(allNeed,skills),
      subtotal:sum(chosen,r=>r.purchase.cost),haul:sum(chosen,r=>r.purchase.haul),fees:sum(chosen,r=>r.purchase.fee),
      total:sum(chosen,r=>r.purchase.total),net:sum(chosen,r=>r.purchase.net),volume:sum(chosen,r=>r.purchase.qty*r.volume),
      fullCost:sum(full,r=>r.gross.total),fullCount:full.length,eligible:eligible.length,eligibleCost:sum(eligible,r=>r.candidate.total),
      high:rows.filter(r=>r.demand).length,covered:rows.filter(r=>r.marketQty>0).length};
  }
  return {defaults,plan,cap,training,tick,buy};
})();
if(typeof module!=='undefined')module.exports=StockMath;

if(typeof document!=='undefined')(function(){
  const el=document.getElementById('view-market'),q=s=>el.querySelector(s);
  const num=x=>Number(x).toLocaleString('zh-CN',{maximumFractionDigits:2});
  const price=x=>x>0&&Number.isFinite(x)?num(x):'—';
  const amount=x=>Math.abs(x)>=1e8?num(x/1e8)+' 亿':Math.abs(x)>=1e4?num(x/1e4)+' 万':num(x);
  const stamp=t=>t?new Date(t*1000).toLocaleString('zh-CN',{month:'numeric',day:'numeric',hour:'2-digit',minute:'2-digit'}):'未同步';
  const btn=(action,label,primary=false,off=false)=>`<button type="button" class="btn ${primary?'primary':''}" data-act="${action}" ${off?'disabled':''}>${label}</button>`;
  const opt=(v,label,selected)=>`<option value="${esc(v)}" ${String(v)===String(selected)?'selected':''}>${esc(label)}</option>`;
  const field=(name,label,value,max=1e12,step='any',hint='')=>`<label>${label}<input class="minput" type="number" min="0" max="${max}" step="${step}" name="${name}" value="${value??''}" placeholder="${hint}" ${hint?'':'required'}></label>`;
  let data,model,busy=false,poll,filter='全部',term='',lastRefresh=0;
  async function api(action,extra={}){
    const res=await fetch('/api/characters/market',action?{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({action,owner:data?.owner,site:data?.site,...extra})}:{cache:'no-store'});
    const v=await res.json();
    if(!res.ok)throw new Error(v.error||'无法读取铺货数据');
    return v;
  }
  async function run(fn){
    if(busy)return;
    busy=true;el.setAttribute('aria-busy','true');
    try{await fn()}catch(e){
      toast(e.message);
      if(!data)el.innerHTML=`<div class="panel stockbox">${esc(e.message)} ${btn('reload','重试')}</div>`;
      else if(q('#stock-msg'))q('#stock-msg').textContent=e.message;
    }finally{busy=false;el.removeAttribute('aria-busy')}
  }
  function update(v){
    data=v;
    paint();
    clearTimeout(poll);
    if(data.progress)poll=setTimeout(function check(){
      if(busy||!el.offsetWidth||q('dialog[open]')||q('details[open]')||q('#stock-search:focus')){poll=setTimeout(check,2500);return}
      run(async()=>update(await api('view')));
    },3500);
  }
  async function save(cfg){
    const v=await api('save',{plan:cfg,version:data.record?.version||0});
    data.record={...data.record,version:v.version,plan:cfg};
    paint();
    toast('铺货计划已保存');
  }
  function paint(){
    const top=q('.stocklist')?.scrollTop||0;
    model=StockMath.plan(data,data.record?.plan);
    const {cfg:c,live:l,rows,chosen,high,verified,used,total,fees,haul,net,training,limit,occupied,slots,held,reserved,fullCost,fullCount,covered,account,tax,allNeed}=model;
    const sites={...data.sites,[data.site]:l.station?.name||data.sites[data.site]||'选择建筑'};
    const ready=data.site&&data.owner;
    const stat=(title,val,note,color='')=>`<section><span>${title}</span><b class="${color}">${val}</b><small>${note}</small></section>`;
    const quoted=rows.filter(r=>r.fresh).length;
    const batch=StockMath.training(used+occupied+held,l.skills);
    const describe=training=>training?`${['贸易学','零售技巧','批发技巧','商业巨头','市场学'].map((s,i)=>s+' '+training.lv[i]).join(' · ')}（${training.limit} 单）`:'超过单角色上限 305 单';
    const err=[...new Set((l.errors||[]).map(e=>e.split(' · ')[0]))];
    const issue=l.station?.type&&l.station.type!==35833?'所选建筑不是铁壁，请核实目的地':err.length?`${err.join('、')}未同步，请检查授权和建筑访问权限`:l.at?'已过期或信息不全，需重新同步':'待同步角色和建筑市场';
    const freshAt=Math.min(...rows.filter(r=>r.quoteAt).map(r=>r.quoteAt),data.now);
    el.innerHTML=`<div class="panel stockbox">
      <div class="stockline"><strong>弹药铺货</strong>
        <select aria-label="铺货角色" class="minput" id="stock-owner">${data.pilots.map(p=>opt(p.id,p.name,data.owner)).join('')}</select>
        <select aria-label="目标市场" class="minput" id="stock-site">${Object.entries(sites).map(([id,s])=>opt(id,s,data.site)).join('')}${opt('new','输入建筑 ID…')}</select>
        <span class="stockspace"></span>
        ${btn('authorize','授权市场',false,!data.owner)}${btn('sync','同步订单与成交',true,!ready)}${btn('prices',data.progress?`更新中 · ${data.progress-1} 项`:'刷新吉他卖价',false,!!data.progress)}
      </div>
      <div class="stockline stocknote"><span class="${verified?'sg':'sy'}">${verified?'已核对铁壁卖单':'仅试算 · '+esc(issue)}</span> · 角色 ${stamp(l.at)} · 吉他 ${quoted?stamp(freshAt):'待刷新'} · 有效快照 ${quoted}/${rows.length}
      ${data.warning?`<span class="sr">${esc(data.warning)}</span>`:''}<span id="stock-msg" class="sr"></span></div>
      <div class="stockstats">
        ${stat('本批投入 / '+amount(c.budget)+' ISK',amount(total),`预留库存 ${amount(reserved)} · 余 ${amount(c.budget-total-reserved)}`,'sa')}
        ${stat('建议采购 / 全品种',`${used} <i>/ ${rows.length}</i>`,`建制 ${chosen.filter(r=>r.demand).length}/${high} · 市场已有 ${l.market?covered:'未知'}`)}
        ${stat(l.skills&&l.orders?'剩余可用订单':'假设可用订单',`${slots} <i>/ ${limit}</i>`,`占用 ${l.orders?occupied:'未知'} · 待挂 ${held} · 新增 ${used}`,used<model.eligible?'sy':'')}
        ${stat('本批售罄预计净利',amount(net),`会计学 ${account} · 税 ${num(tax*100)}% · 经纪 ${c.broker}%`,net>0?'sg':'')}
      </div>
      <div class="stocknote">采购 ${amount(model.subtotal)} ＋ 运费 ${amount(haul)}（${num(model.volume)} m³）＋ 挂单费 ${amount(fees)}　·　全铺可足量估价 ${fullCount}/${rows.length} 种，共 ${amount(fullCost)} ISK，另 ${rows.length-fullCount} 种缺货或深度不足。<br>
      全品种含其他占单需 ${allNeed} 单，${l.skills&&l.orders?(limit>=allNeed?'当前技能够用':'当前技能不足'):'实际余量待核对'}。全铺技能　${describe(training)}<br>本批含现有和待挂需 ${used+occupied+held} 单，技能组合　${describe(batch)}</div>
      <details><summary>铺货参数　·　吉他卖单均价 ＋ ${num(c.freight)} ISK/m³ 运费，${c.margin?'税前毛利率':'到岸加价'} ${c.markup}%　·　建制 ${c.scale}% / 低频 ${c.low}%</summary>
      <form id="stock-settings" class="stockform">
      ${field('budget','总预算（ISK）',c.budget,1e15)}${field('freight','每 m³ 运费',c.freight)}
      <label>定价方式<select name="margin" class="minput">${opt(0,'到岸成本加价',+c.margin)}${opt(1,'税前毛利率',+c.margin)}</select></label>
      ${field('markup','定价比例 %',c.markup,95)}${field('broker','总经纪费 %',c.broker,80)}
      ${field('scale','建制备货 %',c.scale,1000)}${field('low','低频备货 %',c.low,1000)}
      ${field('lowMark','余量标红 %',c.lowMark,100)}
      ${l.skills?'':field('accounting','模拟会计学',c.accounting,5,1)+field('slots','模拟总订单',c.slots,305,1)}
      <button class="btn primary" ${ready?'':'disabled'}>保存并重算</button></form>
      <div class="stocknote">建制高频按装配数量 × 舰船目标汇总，至少备一艘用量。非建制低频按一批 1,000 发，晶体 8 枚，超大型 100 发等试算。全铺按建制 100% 和低频一批，不扣现有库存。先覆盖品种，同频先买便宜的。海军同属性仅取吉他最低卖价品种。<br>
      按吉他 4-4 前 50 档卖单逐档计价，建议价向上取有效报价。默认总经纪费 1% 仅为估算，请按建筑实际费率修改。税后净利未计改价费。已挂与在途按成本加运费占用预算。成交取 ESI 可见的近 30 天个人交易。角色和建筑快照 20 分钟有效，吉他报价 1 小时有效。</div></details></div>
      <div class="panel stocktable">
      <div class="stockline stocktools"><input class="minput" type="search" id="stock-search" value="${esc(term)}" placeholder="搜索中英文名、类别或建制">
      <select class="minput" id="stock-filter" aria-label="筛选弹药">${Object.entries(filters).map(([k,f])=>opt(k,k+' · '+rows.filter(f).length,filter)).join('')}</select>
      <span id="stock-count" class="stocknote"></span><span class="stockspace"></span>${btn('export','导出明细')}${btn('carry','整批到货',false,!rows.some(r=>r.stock&&!r.over.arrived))}${btn('basket',`${verified?'采购清单':'试算清单'} · ${used}`,true,!used)}</div>
      <div class="stocklist"><table><thead><tr>${['高槽武器弹药','目标 / 在售','市场量 / 最低价','吉他卖一 / 运费','单位成本 / 保本','建议挂价 / 净利¹','销量 7天 / 30天','本批采购 / 投入','状态 / 编辑'].map(t=>`<th>${t}</th>`).join('')}</tr></thead><tbody></tbody></table></div>
      <div class="stocknote stockfoot">¹ 本批单件税后净利。本批成本按采购均价，库存成本按手填、吉他近 30 天成交均价、批次估价、卖一依次取值，保本含运费和税费。红色余量表示即将售罄或已售罄。点品名调整数量、成本和到货情况。清单包含所有入选项，不受搜索影响。</div></div>
      <dialog class="stockdialog"></dialog>`;
    draw(); q('.stocklist').scrollTop=top;
  }
  const filters={'全部':()=>true,'建制高频':r=>r.demand>0,'非建制低频':r=>!r.demand,'T2':r=>r.tier==='T2','海军':r=>r.tier==='海军','建议采购':r=>r.purchase,'市场已有':r=>r.others,'在途':r=>r.stock&&!r.over.arrived,'待上架':r=>r.stock&&r.over.arrived,'即将售罄':r=>r.warn,'亏损风险':r=>r.risk||r.carryNet<0||r.reason==='亏损拦截','未入选':r=>!r.purchase};
  function draw(){
    const {rows,live:l}=model;
    const list=rows.filter(filters[filter]).filter(r=>[r.group,...r.uses.map(u=>u.fit),...r.variants.map(x=>x.en+' '+x.zh)].join(' ').toLowerCase().includes(term.trim().toLowerCase()));
    q('#stock-count').textContent=list.length+' 种';
    const cell=(a,b,c='')=>`<td class="${c}">${a}<small>${b}</small></td>`;
    q('tbody').innerHTML=list.map(r=>{
      const b=r.purchase,profit=b?b.net/b.qty:r.stock?r.carryNet/r.stock:null;
      const bad=r.risk||r.carryNet<0||r.reason==='亏损拦截';
      return `<tr><td><button class="stockname" data-row="${r.key}">${esc(r.zh)}</button><small title="${esc(r.en)}"><span class="${r.demand?'sa':''}">${r.demand?'建制高频':'低频'}</span> · ${esc(r.tier)} · ${esc(r.en)}</small></td>
      ${cell(num(r.goal),l.orders?`<span class="${r.warn?'sr':''}">${num(r.mine)} ${r.warn?'余量低':''}</span>`:'未知')}
      ${cell(l.market?num(r.marketQty):'未知',price(r.minMarket))}
      ${cell(price(r.p),num(r.freight),r.fresh?'':'sy')}
      ${cell(price(b?b.cost/b.qty:r.cost),b?price(b.floor):r.cost?price(r.low):'—')}
      ${cell(price(b?.ask||r.ask),profit===null?'—':`<span class="${profit<0?'sr':'sg'}">${num(profit)}</span>`,bad?'sr':'sa')}
      ${cell(l.trades?num(r.week):'—',l.trades?num(r.sold):'—')}
      ${cell(b?num(b.qty):'—',b?amount(b.total):r.stock?'库存 '+num(r.stock):'—')}
      <td><button class="stocktag ${bad?'sr':b?'sg':r.stock?'sa':''}" data-row="${r.key}">${bad?'亏损风险':esc(r.reason)}</button></td></tr>`;
    }).join('')||'<tr><td colspan="9">没有符合条件的弹药</td></tr>';
  }

  function dialog(title,body){
    const d=q('dialog');
    d.innerHTML=`<div class="stockline"><strong>${title}</strong><span class="stockspace"></span>${btn('close','关闭')}</div>${body}`;
    d.showModal();
  }
  function edit(r){
    const a=r.over;
    dialog(esc(r.zh),`<p>${esc(r.en)} · ${esc(r.group)} · ${num(r.volume)} m³</p>
      <p class="stocknote">${r.uses.length?r.uses.map(u=>`${esc(u.fit)} ${u.count} 艘 × ${num(u.qty)}`).join('　')+'　合计 '+num(r.demand):'非建制，每批 '+r.lot}
      <br>同属性比价　${r.variants.map(x=>esc(x.zh)+' '+price(data.quotes[x.id]?.levels[0]?.[0])).join('　')}<br>
      本人最低挂价 ${price(r.listed)}　吉他近 30 天买入均价 ${price(r.paid)}　近 30 天销售额 ${model.live.trades?amount(r.sales):'未知'}<br>
      建议挂价 ${price(r.purchase?.ask||r.ask)}　库存进价 ${price(r.cost)}　库存保本 ${r.cost?price(r.low):'—'}　${r.purchase?`预计买入均价 ${price(r.purchase.cost/r.purchase.qty)}，最高档 ${price(r.purchase.top)}`:''}</p>
      <form id="stock-item" data-key="${r.key}" class="stockform">
      ${field('goal','目标数量',a.goal,1e10,1,'自动 '+r.goal)}${field('cost','实购单价（不含运费）',a.cost,1e12,'any','自动估价')}${field('carry','未挂单库存（含在途）',r.stock,1e10,1)}
      <label><input name="arrived" type="checkbox" ${a.arrived?'checked':''}> 已到货</label>
      <label><input name="skip" type="checkbox" ${a.skip?'checked':''}> 排除采购</label>
      <button class="btn primary">保存</button></form>
      <p class="stocknote">已上架后请同步订单，将未挂单库存改为剩余件数。清空目标或实购价可恢复自动计算。请用实际购入价复核库存保本价。</p>`);
  }
  function basket(){
    const {chosen,verified,total,net}=model;
    dialog(`${verified?'采购':'试算'}清单 · ${chosen.length} 种`,`
    <p class="${verified?'sg':'sy'}">${verified?'已避开铁壁上其他卖家的同类卖单。':'尚未完整核对角色、订单和铁壁市场。仅供估算，请勿直接采购。'}</p>
    <p>预计投入 ${num(total)} ISK　售罄净利 ${num(net)} ISK</p>
    <textarea readonly rows="13">${esc(chosen.map(r=>r.en+'\t'+r.purchase.qty).join('\n'))}</textarea>
    <p class="stocknote">复制后可粘贴到游戏多买。请核对成交金额及数量，实际购入后再标记在途。此操作仅记录本地库存。</p>
    <div class="stockline">${btn('copy',verified?'复制购买清单':'复制试算清单',true)}${btn('bought','已买齐，记为在途',false,!verified)}</div>`);
  }
  function exportRows(){
    const rows=[['核对','弹药','英文名','物品ID','类别','等级','频率','建制用量','铺货目标','个人在售','市场在售','其他卖家','最低挂价','卖一','单件运费','进价参考','库存保本价','建议挂价','7日销量','30日销量','30日销售额','库存','状态','采购量','本批吉他均价','最高买价','本批保本价','投入','预计净利']];
    const l=model.live;
    for(const r of model.rows){
      const b=r.purchase;
      rows.push([model.verified?'已核对':'试算',r.zh,r.en,r.id,r.group,r.tier,r.demand?'建制高频':'低频',r.demand,r.goal,l.orders?r.mine:'',l.market?r.marketQty:'',l.market?r.others:'',Number.isFinite(r.minMarket)?r.minMarket:'',r.p||'',r.freight,r.cost||'',r.cost?r.low:'',b?.ask||r.ask||'',l.trades?r.week:'',l.trades?r.sold:'',l.trades?r.sales:'',r.stock,r.reason,b?.qty||0,b?b.cost/b.qty:'',b?.top,b?.floor,b?.total,b?.net]);
    }
    const csv=rows.map(row=>row.map(x=>'"'+String(typeof x==='number'?Math.round(x*100)/100:x??'').replaceAll('"','""')+'"').join(',')).join('\r\n');
    const a=document.createElement('a');
    a.href=URL.createObjectURL(new Blob(['\ufeff'+csv],{type:'text/csv;charset=utf-8'}));
    a.download=`弹药铺货-${model.verified?'计划':'试算'}.csv`;a.click();setTimeout(()=>URL.revokeObjectURL(a.href),3000);
  }
  function changed(modify){
    const c=structuredClone(model.cfg);
    for(const r of model.rows){
      const patch=modify(r);
      if(patch)c.rows[r.key]={...r.over,...patch};
    }
    return save(c);
  }
  el.addEventListener('click',ev=>{
    const b=ev.target.closest('button[type="button"],button[data-row]');
    if(!b)return;
    run(async()=>{
    if(b.dataset.row)return edit(model.rows.find(r=>r.key==b.dataset.row));
    const act=b.dataset.act;
    if(act==='close')q('dialog').close();
    else if(act==='copy')toast(await copyText(q('textarea').value)?'已复制':'请手动复制');
    else if(act==='reload')update(await api());
    else if(act==='authorize')location.assign((await api('authorize')).url);
    else if(act==='sync'||act==='prices'){
      q('#stock-msg').textContent='正在读取 ESI…';
      update(await api(act));
    }else if(act==='basket'||act==='export'){
      paint();
      if(act==='export')exportRows();else basket();
    }else if(act==='bought'){
      const check=StockMath.plan(data,model.cfg);
      if(!check.verified||check.chosen.length!==model.chosen.length){paint();toast('快照已过期，请重新同步');return}
      if(confirm('确认已购买清单内全部弹药？将按预估价记录在途，实际价格可在各行修正。'))
        await changed(r=>r.purchase&&{holdingId:r.id,estimate:r.purchase.cost/r.purchase.qty,carry:r.purchase.qty,arrived:false});
    }else if(act==='carry'&&confirm('把所有在途弹药标记为已到货？')){
      await changed(r=>r.stock&&!r.over.arrived&&{arrived:true});filter='待上架';paint();
    }
    });
  });
  el.addEventListener('input',e=>{if(e.target.id==='stock-search'){term=e.target.value;draw()}});
  el.addEventListener('change',e=>{
    if(e.target.id==='stock-filter'){filter=e.target.value;draw()}
    if(['stock-owner','stock-site'].includes(e.target.id))run(async()=>{
      const owner=Number(q('#stock-owner').value),site=Number(q('#stock-site').value==='new'?prompt('目标铁壁建筑 ID'):q('#stock-site').value);
      if(!site){paint();return}
      try{update(await api('target',{owner,site}))}catch(e){paint();throw e}
    });
  });
  el.addEventListener('submit',e=>{
    e.preventDefault();
    const f=e.target,v=Object.fromEntries(new FormData(f));
    run(async()=>{
      if(f.id==='stock-settings'){
        const c={...model.cfg};
        for(const [k,x] of Object.entries(v))c[k]=k==='margin'?x==='1':Number(x);
        await save(c);
      }else if(f.id==='stock-item'){
        await changed(r=>r.key==f.dataset.key&&{goal:v.goal===''?undefined:+v.goal,cost:+v.cost||undefined,carry:+v.carry,holdingId:+v.carry?r.id:undefined,arrived:!!v.arrived,skip:!!v.skip});
      }
    });
  });
  function stalePrices(){
    return !data.progress&&Date.now()-lastRefresh>600000&&model.rows.some(r=>!r.fresh);
  }
  async function refreshPrices(){
    lastRefresh=Date.now();
    update(await api('prices'));
  }
  window.openStocking=()=>run(async()=>{
    const back=location.hash.match(/^#market-(\d+)$/);
    history.replaceState(null,'','#market');
    if(!data)el.innerHTML='<div class="panel stockbox">读取铺货计划…</div>';
    update(await api());
    if(stalePrices())await refreshPrices();
    if((back&&Number(back[1])===data.owner)||(model.live.market&&model.live.orders&&Date.now()/1000-model.live.at>900))update(await api('sync'));
  });
  function fromHash(){if(/^#market(-\d+)?$/.test(location.hash))document.querySelector('[data-view="market"]').click()}
  window.addEventListener('hashchange',fromHash);fromHash();
  setInterval(()=>{
    if(!data||busy||document.hidden||!el.offsetWidth||q('dialog[open],details[open]')||el.contains(document.activeElement)&&document.activeElement.matches('input,select'))return;
    const live=model.live;
    if(live.orders&&live.market&&Date.now()/1000-live.at>900)run(async()=>update(await api('sync')));
    else if(stalePrices())run(refreshPrices);
    else if((model.verified&&Date.now()/1000-live.at>=1200)||model.rows.some(r=>r.fresh&&Date.now()/1000-r.quoteAt>3600))paint();
  },60000);
})();
