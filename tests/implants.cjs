const assert=require('node:assert/strict');
const {optimize,measure,alternatives}=require('../web/implants.js');
const catalog=require('../data/implants.json');
const family=k=>catalog.items.filter(p=>p.family===k).map(p=>({...p,price:p.grade*10000000}));
const fixed=(k,g)=>measure(family(k).filter(p=>p.grade===g)).value.toFixed(2);
assert.equal(fixed('Snake',3),'24.74');
assert.equal(fixed('Amulet',3),'53.63');
assert.equal(fixed('Rapture',3),'-38.11');
assert.equal(fixed('Wedge',2),'32.00');
assert.equal(fixed('Grail',1),'35.00');
assert.equal(fixed('Mimesis',3),'69.67');
for(const name of Object.keys(catalog.families)){
 const group=family(name), r=optimize(group);
 assert.equal(r.count,(group.length/6)**6);
 assert.equal(r.best.ratio,Math.max(...r.curve.map(x=>x.ratio)));
 assert.ok(r.curve.every((x,i,a)=>!i||x.cost>a[i-1].cost&&x.gain>a[i-1].gain));
}
let a=family('Snake');
for(const p of a)if(p.slot===1)p.price=p.grade===3?1:1e9;
let r=optimize(a,{budget:51000000});
assert.deepEqual(r.best.parts.map(p=>p.grade),[3,1,1,1,1,1]);
assert.equal(r.best.cost,50000001);
assert.equal(optimize(a,{skill:1}).count,0);
assert.equal(optimize(a,{locked:{1:0},empty:true}).best.parts[0],null);
assert.equal(optimize(a.filter(p=>p.slot!==6)).count,0);
const test=[{slot:1,learn:3,price:20,pure:true},{id:2,slot:1,learn:4,price:12,skill:3},
  {slot:1,learn:3,price:0,skill:1},{slot:2,learn:3,price:1,skill:1},{slot:1,learn:2,price:3,skill:1}];
assert.deepEqual(alternatives(test,3)[0].matches.map(p=>p.id),[2]);
assert.equal(alternatives(test,3,2)[0].matches.length,0);
console.log('All implant tests passed',Object.keys(catalog.families).length,'families');
