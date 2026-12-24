"""Headless test of the purchase tab with no ESI, clipboard or personal data access."""
from pathlib import Path
from urllib.parse import urlsplit
from playwright.sync_api import sync_playwright

web = Path(__file__).resolve().parents[1] / "web"
fit = dict(name='Test <img src=x>', hull='Curse', ship_type_id=20125, items=[], fitting_id=0)
task = dict(id='key', owner=11, pilot='Pilot', fit=fit, qty=1, done=False, updated=0)
actions = []

def serve(route):
    u = urlsplit(route.request.url)
    if u.hostname != 'localhost':
        return route.abort()
    if u.path == '/api/characters/procurement':
        data = route.request.post_data_json
        action = data['action']
        actions.append(action)
        if action == 'sync':
            assert data['owner'] == 11
            fit.update(items=[dict(name='Module', type_id=10, quantity=5)], fitting_id=12)
            task.update(updated=1000)
        if action == 'qty':
            task.update(qty=data['qty'])
        if action == 'done':
            task.update(done=data['done'])
        return route.fulfill(json=dict(tasks=[task], pilots=[dict(id=11,name='Pilot')], catalog=[],issues=[]))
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
    browser.close()
    print('PASS purchase tab: pending, matching, quantity, clipboard, transfer, completion, restore, OAuth return')
