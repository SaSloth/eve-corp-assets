"""Run with Python Playwright and Edge. All HTTP responses use fixtures."""
from pathlib import Path
from urllib.parse import urlsplit
import os
from playwright.sync_api import sync_playwright

web = Path(__file__).resolve().parents[1] / 'web'
def row(i, k, name, qty, price, place=1, path=''):
    return dict(item=i, kind=k, name=name, qty=qty, price=price, place=place,
                station='Jita IV' if place==1 else 'Amarr', path=path, flag='Cargo', label='', copy=False)

people = [
    dict(id=10, name='Pilot Alpha', fetched=1766111111, error='', rows=[
        row(1, 34, 'Tritanium', 5000, 4, path='Raven › Container Alpha'),
        row(2, 638, 'Raven', 1, 298000000),
        row(3, 98, '<img src=x onerror=alert(1)>', 1, None)]),
    dict(id=20, name='Pilot Beta', fetched=1766111222, error='同步超时', rows=[
        row(4, 34, 'Tritanium', 100, 4, 2), row(5, 638, 'Raven', 1, 298000000, 2)])]
posts = []
def serve(route):
    u=urlsplit(route.request.url)
    if u.hostname != 'localhost':
        return route.abort()
    if route.request.method=='POST':
        posts.append(u.path+'?'+u.query)
        if u.path.endswith('/remove'):
            people.pop()
        return route.fulfill(json={'ok':True})
    if u.path=='/api/characters':
        return route.fulfill(json=dict(busy=False, people=people, revision=1, warning='', configured=True))
    if u.path.startswith('/api/'):
        return route.fulfill(json={'configured':True,'authed':False})
    path=web/(u.path.lstrip('/') or 'index.html')
    if path.is_file():
        return route.fulfill(path=path)
    return route.abort()

with sync_playwright() as p:
    b=p.chromium.launch(channel='msedge', headless=True)
    page=b.new_page(viewport={'width':1280,'height':900})
    errors=[]
    page.on('pageerror', lambda err: errors.append(str(err)))
    page.set_default_timeout(4000)
    page.route('**/*',serve)
    page.goto('http://localhost:18000/#characters')
    page.wait_for_selector('.ca-group')
    assert page.locator('.ca-group').count()==3 and not page.locator('#ca-results img').count()
    assert '5,103' in page.inner_text('#ca-stats') and '1 条未计价' in page.inner_text('#ca-stats')
    group=page.locator('.ca-group',has_text='Tritanium')
    assert '5,100' in group.inner_text() and '20,400' in group.inner_text()
    group.click()
    assert page.locator('.ca-detail:visible').count()==2
    if os.getenv('CA_SCREENSHOT'):
        page.screenshot(path=os.environ['CA_SCREENSHOT'])
    page.fill('#ca-query','Alpha raven trit')
    assert '5,000' in page.inner_text('#ca-results') and '5,100' not in page.inner_text('#ca-results')
    page.click('#ca-reset')
    page.click('[data-owner="20"]')
    assert '101 件' in page.inner_text('#ca-stats')
    page.click('[data-owner="0"]')
    page.select_option('#ca-place','1')
    assert '5,002 件' in page.inner_text('#ca-stats')
    page.click('[data-mode="place"]')
    assert page.locator('.ca-group').count()==1
    page.click('[data-mode="row"]')
    assert page.locator('.ca-detail').count()==3
    page.click('#ca-reset')
    page.click('#btn-theme')
    page.set_viewport_size({'width':390,'height':844})
    assert page.evaluate('document.documentElement.scrollWidth<=innerWidth')
    page.click('[data-refresh="10"]')
    page.wait_for_timeout(180)
    assert posts==['/api/characters/refresh?id=10']
    page.once('dialog',lambda d:d.dismiss())
    page.click('[data-remove="20"]')
    assert len(posts)==1
    page.once('dialog',lambda d:d.accept())
    page.click('[data-remove="20"]')
    page.wait_for_selector('[data-owner="20"]',state='detached')
    assert posts[-1]=='/api/characters/remove?id=20'
    page.click('[data-view="assets"]')
    assert not page.is_visible('#view-characters')
    page.click('[data-view="characters"]')
    assert page.is_visible('#view-characters')
    assert not errors,errors
    b.close()
    print('Character browser tests passed')
