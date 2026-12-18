"""python tools/implants.py eve-online-static-data-latest-jsonl.zip (official EVE SDE)."""
import json, re, sys, zipfile
from pathlib import Path

effects = {
    "Snake": "最大速度", "Amulet": "装甲值", "Nirvana": "护盾容量", "Crystal": "护盾增量器修复量",
    "Asklepian": "装甲维修量", "Ascendancy": "跃迁速度", "Virtue": "探针扫描强度",
    "Halo": "信号半径", "Nomad": "惯性系数", "Rapture": "电容回充时间",
    "Savior": "遥修周期与电耗", "Talisman": "能量发射系统周期", "Edge": "增效剂副作用",
    "Hydra": "无人机跟踪与射程、导弹飞行时间与爆炸速度", "Mimesis": "熵能分解者最大伤害加成",
    "Harvest": "采矿激光器射程", "Centurion": "电子战最佳射程", "Wedge": "病毒耐久度",
    "Talon": "引力感应强度", "Grail": "雷达感应强度", "Spur": "磁力感应强度", "Jackal": "光达感应强度"
}
special = {2082:"能量栅格、电容",2589:"电容回充、CPU",33393:"护盾容量、速度",33394:"敏捷、装甲",
           22715:"速度",22760:"装甲值"}
z = zipfile.ZipFile(sys.argv[1])
def rows(file):
    return map(json.loads,z.open(file+'.jsonl'))
attrs = {r['_key']:r['name'] for r in rows('dogmaAttributes') if 'name' in r}
types = {r['_key']:r for r in rows('types') if r.get('published') and r.get('marketGroupID') and
         (r['groupID']==745 or r['_key'] in special or re.match(r'^(High|Mid|Low)-grade \w+ (Alpha|Beta|Gamma|Delta|Epsilon|Omega)$', r['name']['en']))}
out = dict(build=next(rows('_sde'))['buildNumber'], families={}, items=[])
learning = ['perceptionBonus','memoryBonus','willpowerBonus','intelligenceBonus','charismaBonus']
for r in rows('typeDogma'):
    i = r['_key']
    if i not in types: continue
    t = types[i]
    a = {attrs[v['attributeID']]:v['value'] for v in r['dogmaAttributes']}
    slot = int(a['implantness'])
    item = dict(id=i,name=t['name'].get('zh',t['name']['en']),en=t['name']['en'],slot=slot,
                skill=int(a['requiredSkill1Level']),learn=int(a[learning[slot-1]]) if slot<6 else 0)
    if i in special: item.update(extra=special[i])
    elif t['groupID']==745: item.update(pure=True)
    else:
        grade,family,_=item['en'].split()
        grade={'Low-grade':1,'Mid-grade':2,'High-grade':3}[grade]
        key, = [k for k in a if 'set' in k.lower() and 'Modifier' not in k and 'FAKE' not in k]
        fixed = family=='Wedge' or 'SetLG' in key
        skip = learning+[key,'implantness','requiredSkill1','requiredSkill1Level','techLevel','metaLevelOld',
                         'smugglingChanceBonus','damageMultiplierBonusPerCycleModifier','implantSetHackingVirusCoherenceOmegaSetBonusFAKE']
        base = {v for k,v in a.items() if k not in skip and v}
        assert len(base)==int(slot!=6), (i,base,a)
        item.update(family=family, grade=grade, mult=a[key], base=base.pop() if base else 0, fixed=fixed)
        if family=='Mimesis': item['penalty']=a.get('damageMultiplierBonusPerCycleModifier',0)
        if slot==1:
            name = re.sub(r'^(高级|中级|低级)|[ －—–-]*阿尔法型$','',item['name']).strip()
            out['families'][family]=dict(name=name,effect=effects[family])
    out['items'].append(item)
assert len(out['items'])==len(types) and len(out['families'])==len(effects)
print(out['build'],len(out['items']),out['families'].keys())
Path('data/implants.json').write_text(json.dumps(out, ensure_ascii=False,indent=1)+'\n',encoding='utf8')
