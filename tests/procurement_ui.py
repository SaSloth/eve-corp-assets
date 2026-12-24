"""Headless test of the purchase tab with no ESI, clipboard or personal data access."""
from pathlib import Path
from urllib.parse import urlsplit
from playwright.sync_api import sync_playwright

web = Path(__file__).resolve().parents[1] / "web"
fit = dict(name='Test <img src=x>', hull='Curse', ship_type_id=20125, items=[], fitting_id=0)
task = dict(id='key', owner=11, pilot='Pilot', fit=fit, qty=1, done=False, updated=0)
actions = []
personal = [dict(id=i,name=f'Fit {i}',hull='Huginn',ready=True) for i in range(1,201)]
personal.append(dict(id=300,name='Ice Event',hull='Curse',ready=True))
corp = [dict(id='doc:test',name='Ice Event',hull='Curse',origin='建制检查',ready=True)]
tasks = [task]

def serve(route):
    u = urlsplit(route.request.url)
    if u.hostname != 'localhost':
        return route.abort()
    if u.path == '/api/characters/procurement':
        data = route.request.post_data_json
        action = data['action']
        actions.append(action)
        if action == 'corp_list':
            return route.fulfill(json=dict(catalog=corp))
        if action == 'corp_import':
            if not data['text'].startswith('['):
                return route.fulfill(status=400,json={'error':'EFT 需要标题'})
            corp.append(dict(id='eft:test',name='Export',hull='Huginn',origin='EFT 导入',ready=True))
            return route.fulfill(json=dict(catalog=corp,selected='eft:test'))
        if action == 'corp_add':
            assert data['key']=='doc:test'
            tasks.append(dict(task,id='corp-key',owner=0,corp_key='doc:test',pilot='军团配置 · 建制检查',fit=dict(fit,name='Ice Event')))
            return route.fulfill(json=dict(tasks=tasks,task_id='corp-key'))
        if action == 'add':
            assert data['fitting_id']==300 and data['owner']==11
            tasks.append(dict(task,id='personal-key',fit=dict(fit,fitting_id=300,name='Ice Event')))
        if action == 'sync':
            assert data['owner'] == 11
            fit.update(items=[dict(name='Module', type_id=10, quantity=5)], fitting_id=12)
            task.update(updated=1000)
        if action == 'qty':
            task.update(qty=data['qty'])
        if action == 'done':
            task.update(done=data['done'])
        return route.fulfill(json=dict(tasks=tasks, pilots=[dict(id=11,name='Pilot')], catalog=personal,issues=[]))
    if u.path.startswith('/api/'):
        return route.fulfill(json={'configured':True,'authed':False})
    path = web / (u.path.lstrip('/') or 'index.html')
    if path.is_file():
        return route.fulfill(path=path)
    return route.abort()

with sync_playwright() as pw:
    browser = pw.chromium.launch(channel='msedge',headless=True)
    page = browser.new_page(viewport={'width':1280,'height':900})
    errors = []
    page.on('pageerror',lambda e:errors.append(str(e)))
    page.set_default_timeout(4500)
    page.route('**/*',serve)
    page.goto('http://localhost:18000/#procurement')
    page.wait_for_selector('.po-wait')
    assert not page.locator('#view-procurement img').count()
    assert page.locator('[data-action="copy-all"]').is_disabled()
    page.click('[data-action="sync-task"]')
    page.wait_for_selector('.po-detail table')
    page.fill('#po-qty','3')
    page.press('#po-qty','Tab')
    page.wait_for_function("document.querySelector('.po-detail tr:last-child td:last-child')?.textContent==='15'")
    page.evaluate("window.copyText=async t=>{window.testCopy=t;return true}")
    page.click('[data-action="copy-all"]')
    assert page.evaluate('window.testCopy') == 'Curse\t3\nModule\t15'
    page.click('[data-action="transfer"]')
    assert page.locator('.fitblock textarea').last.input_value() == 'Curse x1\nModule x5'
    assert page.locator('.fitblock .fbships').last.input_value() == '3'
    page.click('[data-view="procurement"]')
    page.click('[data-action="toggle"]')
    page.wait_for_selector('.po-task',state='hidden')
    page.click('[data-action="done"]')
    page.click('[data-action="toggle"]')
    page.wait_for_selector('.po-task',state='hidden')
    page.goto('http://localhost:18000/#procurement-11')
    page.wait_for_function("location.hash==='#procurement' && document.querySelector('#po-note')?.textContent.includes('读取到')")
    assert actions.count('sync')==2 and not errors, errors
    page.fill('#po-search','修津 fit 198')
    assert page.locator('.po-result').count()==1
    page.fill('#po-search','不存在')
    assert page.locator('#po-add').is_disabled()
    page.fill('#po-search','CURSE ice')
    page.press('#po-search','Enter')
    page.click('#po-add')
    page.wait_for_function("document.querySelectorAll('.po-task').length===2")
    page.click('[data-action="corp"]')
    page.wait_for_function("document.querySelector('#po-count').textContent==='1 份'")
    assert page.input_value('#po-search')==''
    assert page.locator('#po-add').is_disabled()
    page.fill('#po-search','诅咒级 Event')
    page.click('.po-result')
    page.click('#po-add')
    page.wait_for_function("document.querySelectorAll('.po-task').length===3")
    assert '建制检查' in page.inner_text('.po-detail')
    page.click('[data-action="import"]')
    page.fill('#po-eft','invalid')
    page.click('[data-action="save-import"]')
    page.wait_for_selector('#po-import-error:not(:empty)')
    page.fill('#po-eft','[Huginn, Export]\nModule')
    page.click('[data-action="save-import"]')
    page.wait_for_selector('#po-remove-import')
    assert 'Export' in page.input_value('#po-search')
    for width in (390,800,1280):
        page.set_viewport_size({'width':width,'height':900})
        assert page.evaluate("document.querySelector('.po-picker').getBoundingClientRect().right<=innerWidth")
    page.click('[data-action="personal"]')
    page.wait_for_function("document.querySelector('#po-count').textContent==='201 份'")
    assert page.locator('#po-add').is_disabled()
    assert not errors,errors
    browser.close()
    print('PASS purchase tab: pending, matching, quantity, clipboard, transfer, completion, restore, OAuth return')
