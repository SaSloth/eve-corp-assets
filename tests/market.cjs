const test=require('node:test');
const assert=require('node:assert/strict');
const stock=require('../web/market.js');
const now=1700000000;
function fixture(){
  const items=[1,2,3].map(id=>({id,key:id===2?1:id,en:'test '+id,lot:1000,volume:.01,uses:id===1?[{fit:'fleet',qty:100,count:25}]:[]}));
  const quotes={1:{at:now,levels:[[110,5000]]},2:{at:now,levels:[[90,200],[100,1000]]},3:{at:now,levels:[[100,1200]]}};
  const live={at:now,station:{name:'site',type:35833},orders:{count:0,sell:{}},skills:{},market:{},trades:[]};
  return {items,quotes,record:{live}};
}
test('only high-slot ammo candidates and exact navy equivalents',()=>{
  const a=require('../data/ammo.json').items;
  assert(!a.some(x=>/Cap Booster|Script|Nanite Repair Paste/.test(x.en)));
  assert(a.some(x=>x.en==='GalvaSurge Condenser Pack M'));
  const key=en=>a.find(x=>x.en===en).key;
  assert.equal(key('Federation Navy Uranium Charge S'),key('Caldari Navy Uranium Charge S'));
  assert.notEqual(key('Federation Navy Uranium Charge S'),key('Caldari Navy Antimatter Charge S'));
});
test('Jita price levels, freight, margin, order rounding and losses',()=>{
  let d=fixture(),m=stock.plan(d,{},now);
  assert.equal(m.verified,true);
  assert.equal(m.rows.length,2);
  let r=m.rows[0];
  assert.equal(r.id,2);
  assert.equal(r.goal,250);
  assert.equal(r.purchase.cost,23000);
  assert.equal(r.purchase.haul,2500);
  assert.equal(r.purchase.ask,112.2);
  assert.equal(stock.plan(d,{margin:true},now).rows[0].purchase.ask,113.4);
  assert.equal(stock.plan(d,{broker:2},now).chosen.length,0);
  assert.equal(stock.tick(10000.01),10010);
  assert.equal(stock.plan(d,{scale:0},now).used,1);
});
test('external orders including equivalent ammo block procurement; personal inventory is subtracted',()=>{
  const d=fixture(),l=d.record.live;
  l.market[1]={price:200,qty:2};
  assert.equal(stock.plan(d,{},now).used,1);
  delete l.market[1];
  l.orders.count=1;
  l.market[2]=l.orders.sell[2]={price:120,qty:50};
  l.trades=[{id:2,buy:false,qty:5,price:120,date:new Date(now*1000).toISOString()}];
  const x=stock.plan(d,{},now);
  assert.equal(x.rows[0].week,5);
  assert.equal(x.rows[0].warn,true);
  assert.equal(x.rows[0].purchase.qty,200);
  assert.equal(x.slots,4);
  assert.equal(stock.plan(d,{rows:{1:{cost:140}}},now).rows[0].risk,true);
  assert.equal(stock.plan(d,{rows:{1:{carry:200,holdingId:2}}},now).rows[0].reason,'在途');
  assert.equal(stock.plan(d,{},now+1300).verified,false);
  assert.equal(stock.plan(d,{},now+3601).used,0);
  delete l.market;
  assert.equal(stock.plan(d,{},now).verified,false);
});
test('cash and order limits, skill prerequisites',()=>{
  const d=fixture();
  d.record.live.orders.count=4;
  let m=stock.plan(d,{budget:15000},now);
  assert.equal(m.used,1);
  assert(m.total<=15000);
  assert.equal(m.chosen[0].purchase.qty,100);
  assert.equal(stock.plan(d,{budget:1},now).used,0);
  assert.equal(stock.training(306),null);
  assert.equal(stock.training(305).limit,305);
  assert.deepEqual(stock.training(233).lv,[3,5,5,3,4]);
  assert.equal(stock.cap({3443:5,3444:5,16596:5,18580:3}),241);
});
