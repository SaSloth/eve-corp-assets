"""python tools/ammo.py eve-online-static-data-latest-jsonl.zip"""
import json, sys, zipfile
from pathlib import Path

z = zipfile.ZipFile(sys.argv[1])
def rows(key):
    return map(json.loads, z.open(key+'.jsonl'))

groups = {r['_key']:r['name'] for r in rows('groups') if r['categoryID']==8}
types = {r['_key']:r for r in rows('types') if r.get('published') and r.get('marketGroupID') and r['groupID'] in groups}
dogma = {r['_key']:r for r in rows('typeDogma') if r['_key'] in types}
weapons = {83,85,86,88,89,90,394,395,396,863,864,1010,1158,372,373,374,375,376,377,384,385,386,387,476,648,653,654,655,656,657,772,1019,1677,1678,1987,1989,4061,4062,4808}
navies = ('Republic Fleet ', 'Imperial Navy ', 'Caldari Navy ', 'Federation Navy ', 'Ammatar Navy ')
items = []
equiv = {}
for i,t in sorted(types.items()):
    name=t['name']['en']
    g=t['groupID']
    if g not in weapons: continue
    family=groups[g]
    size=next((int(a['value']) for a in dogma.get(i,{}).get('dogmaAttributes',[]) if a['attributeID']==128),0)
    tier='T2' if t.get('metaGroupID')==2 else '海军' if name.startswith(navies) else '其他'
    if g in {86,374,375}: lot=8
    elif g in {1677,1678,476,1019} or size==4: lot=100
    elif g==4808: lot=10
    else: lot=1000
    key=i
    if tier=='海军' and i in dogma:
        a=dogma[i]
        sig=(g,t['volume'],tuple(sorted((x['attributeID'],x['value']) for x in a.get('dogmaAttributes',[]))),
             tuple(sorted((x['effectID'],x.get('isDefault',False)) for x in a.get('dogmaEffects',[]))))
        if sig[2]: key=equiv.setdefault(sig,i)
    items.append(dict(id=i,key=key,en=name,zh=t['name'].get('zh',name),group=family.get('zh',family['en']),tier=tier,
                      volume=t['volume'],lot=lot,base=tier!='其他'))
out=dict(build=next(rows('_sde'))['buildNumber'],items=items)
Path('data/ammo.json').write_text(json.dumps(out,ensure_ascii=False,separators=(',',':'))+'\n',encoding='utf8')
print(len(items),'charges,',sum(t['base'] for t in items),'candidates,',len({t['key'] for t in items if t['base']}),'distinct')
