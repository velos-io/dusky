'use strict';

const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');

const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const origin = 'http://dusky-fixture.test';
const board = readFileSync('board.html', 'utf8');

const hostileTitle = '<img src=x onerror="window.__xssTitle=1"> "double" \'single\' \\\'bs-apos\\\' & &amp; café 日本語';
const hostileSlug = '<svg onload="window.__xssSlug=1"> "slug" \'q\' & 東京';
const hostileDep = '<img src=x onerror="window.__xssDep=1">\'';
const hostileCli = '<b onmouseover="window.__xssCli=1">\'gemini\'</b>';
const hostileFallbackSlug = '<img src=x onerror="window.__xssFallback=1">&\'fallback\'';
const hostileCode = 'T4\'" onclick="window.__xssCode=1"><img src=x onerror="window.__xssCode=2">';
const hostileProviderId = 'prov\'" onclick="window.__xssProvider=1">';
const hostileProviderName = '<img src=x onerror="window.__xssProviderName=1"> Provider & Co';

const hostileTask = {
    code: 'T1',
    title: hostileTitle,
    slug: hostileSlug,
    priority: 'HIGH',
    stage: 'PENDING',
    status: 'BACKLOG',
    paused: true,
    blocked_by: ['T2', hostileDep],
    cli_override: hostileCli,
    created: '<img on=1>',
};

const ordinaryTask = {
    code: 'T2',
    title: 'Ordinary task',
    slug: 'ordinary-task',
    priority: 'MEDIUM',
    stage: 'PENDING',
    status: 'BACKLOG',
    paused: true,
    created: '2026-12-10T01:00:00Z',
};

const fallbackTask = {
    code: 'T3',
    title: '',
    slug: hostileFallbackSlug,
    priority: 'LOW',
    stage: 'PENDING',
    status: 'BACKLOG',
    paused: true,
    created: '2026-12-10T02:00:00Z',
};

const malformedCodeTask = {
    code: hostileCode,
    title: 'Malformed code card',
    slug: 'malformed-code',
    priority: 'HIGH',
    stage: 'PENDING',
    status: 'BACKLOG',
    paused: true,
};

const activeHostilePidTask = {
    code: 'T5',
    title: 'Active task with crafted pid',
    slug: 'active-task',
    priority: 'HIGH',
    stage: 'IN_PROGRESS',
    status: 'IMPLEMENT_IN_PROGRESS',
    paused: false,
    pid: '<img src=x onerror="window.__xssPid=1">',
};

const queuedHostilePosTask = {
    code: 'T6',
    title: 'Queued task with crafted position',
    slug: 'queued-task',
    priority: 'HIGH',
    stage: 'PENDING',
    status: 'BACKLOG',
    paused: true,
    queued: true,
    queue_position: '<img src=x onerror="window.__xssQueue=1">',
};

async function verifyMetadataEscaping() {
    const browser = await chromium.launch({ timeout: 10000 });
    try {
        const page = await browser.newPage();
        page.setDefaultTimeout(3000);
        const unexpectedRequests = [];
        const pageErrors = [];
        const actionRequests = [];
        page.on('pageerror', error => pageErrors.push(error.message));

        let tasks = [hostileTask, ordinaryTask, fallbackTask, malformedCodeTask, activeHostilePidTask, queuedHostilePosTask];
        await page.route('**/*', async route => {
            const request = route.request();
            const url = new URL(request.url());
            if (url.origin !== origin) {
                unexpectedRequests.push(request.method() + ' ' + request.url());
                await route.abort();
                return;
            }
            if (request.method() === 'POST') {
                actionRequests.push({
                    pathname: url.pathname,
                    body: request.postData() || '',
                });
                if (url.pathname === '/api/tasks/T2/start') {
                    await route.fulfill({ json: { status: 'started', task_code: 'T2' } });
                    return;
                }
                if (url.pathname === '/api/tasks/T2/provider') {
                    const parsed = JSON.parse(request.postData() || '{}');
                    await route.fulfill({ json: { effective_provider: parsed.provider || 'gemini' } });
                    return;
                }
                unexpectedRequests.push('POST ' + url.pathname);
                await route.abort();
                return;
            }
            if (request.method() !== 'GET') {
                unexpectedRequests.push(request.method() + ' ' + request.url());
                await route.abort();
                return;
            }
            switch (url.pathname) {
                case '/':
                    await route.fulfill({ contentType: 'text/html', body: board });
                    break;
                case '/api/tasks':
                    await route.fulfill({ json: tasks });
                    break;
                case '/api/health':
                    await route.fulfill({ json: { service: 'Dusky', status: 'ok' } });
                    break;
                case '/api/settings':
                    await route.fulfill({
                        json: {
                            theme: 'dark',
                            provider: 'gemini',
                            parallelism: 1,
                            active_slots: 0,
                            slots: [],
                            available_providers: [
                                { id: 'gemini', name: 'Gemini', accessible: true },
                                { id: hostileProviderId, name: hostileProviderName, accessible: true },
                            ],
                        },
                    });
                    break;
                case '/api/bin':
                case '/api/tasks/T2/artifacts':
                case '/api/tasks/T2/logs':
                case '/api/tasks/T2/chat-history':
                    await route.fulfill({ json: [] });
                    break;
                case '/api/tasks/T2/analytics':
                    await route.fulfill({ json: null });
                    break;
                case '/api/tasks/T2/stream':
                    await route.fulfill({ status: 204 });
                    break;
                case '/assets/marked.js':
                case '/assets/purify.js':
                case '/assets/mermaid.js':
                    await route.fulfill({ contentType: 'application/javascript', body: '' });
                    break;
                default:
                    unexpectedRequests.push(url.pathname);
                    await route.abort();
            }
        });

        await page.addInitScript(() => {
            const setInterval = window.setInterval.bind(window);
            window.setInterval = (callback, delay, ...args) => {
                if (callback.name === 'refreshBoard') {
                    window.pollBoard = () => callback(...args);
                    return 0;
                }
                return setInterval(callback, delay, ...args);
            };
        });

        await page.goto(origin);
        await page.locator('#task-card-T1 .card-title').waitFor();

        await page.evaluate(() => {
            const render = window.renderTasks;
            window.completedBoardRenders = 0;
            window.renderTasks = next => {
                render(next);
                window.completedBoardRenders++;
            };
        });

        async function assertNoInjection(stageLabel) {
            const xssGlobals = await page.evaluate(() => ({
                title: window.__xssTitle,
                slug: window.__xssSlug,
                dep: window.__xssDep,
                cli: window.__xssCli,
                fallback: window.__xssFallback,
                code: window.__xssCode,
                provider: window.__xssProvider,
                providerName: window.__xssProviderName,
                pid: window.__xssPid,
                queue: window.__xssQueue,
            }));
            for (const [key, value] of Object.entries(xssGlobals)) {
                assert.equal(value, undefined, `${stageLabel}: unexpected XSS global ${key}`);
            }

            const domAudit = await page.evaluate(() => {
                const boardEl = document.getElementById('task-board');
                const injectedImgs = boardEl.querySelectorAll('img').length;
                const injectedScripts = boardEl.querySelectorAll('script').length;
                const unexpectedSvgs = Array.from(boardEl.querySelectorAll('svg'))
                    .filter(el => !el.classList.contains('ui-icon')).length;
                const hostileInlineHandlers = Array.from(boardEl.querySelectorAll('*'))
                    .flatMap(el => Array.from(el.attributes))
                    .filter(attr => attr.name.toLowerCase().startsWith('on'))
                    .filter(attr =>
                        attr.value.includes('__xss')
                        || attr.value.includes('openDeleteTaskModal')
                        || attr.value.includes('scrollToTask')
                        || attr.value.includes('setTaskCli')
                        || attr.value.includes('toggleAgentMenu')
                        || attr.value.includes('handleCardClick')
                    )
                    .map(attr => `${attr.name}=${attr.value}`);
                const titleEl = document.querySelector('#task-card-T1 .card-title');
                const slugEl = document.querySelector('#task-card-T1 .card-slug');
                const fallbackTitleEl = document.querySelector('#task-card-T3 .card-title');
                return {
                    injectedImgs,
                    injectedScripts,
                    unexpectedSvgs,
                    hostileInlineHandlers,
                    titleChildren: titleEl ? titleEl.children.length : -1,
                    slugChildren: slugEl ? slugEl.children.length : -1,
                    fallbackTitleChildren: fallbackTitleEl ? fallbackTitleEl.children.length : -1,
                };
            });

            assert.equal(domAudit.injectedImgs, 0, `${stageLabel}: injected <img> elements`);
            assert.equal(domAudit.injectedScripts, 0, `${stageLabel}: injected <script> elements`);
            assert.equal(domAudit.unexpectedSvgs, 0, `${stageLabel}: unexpected <svg> elements`);
            assert.deepEqual(domAudit.hostileInlineHandlers, [], `${stageLabel}: unsafe inline handlers`);
            assert.equal(domAudit.titleChildren, 0, `${stageLabel}: T1 title must have no child elements`);
            assert.equal(domAudit.slugChildren, 0, `${stageLabel}: T1 slug must have no child elements`);
            assert.equal(domAudit.fallbackTitleChildren, 0, `${stageLabel}: T3 fallback title must have no child elements`);
        }

        // 1. Initial render assertions: literal text, fallback, malformed code isolation.
        await assertNoInjection('initial render');
        assert.equal(await page.locator('#task-card-T1 .card-title').textContent(), hostileTitle);
        assert.equal(await page.locator('#task-card-T1 .card-slug').textContent(), hostileSlug);
        assert.equal(await page.locator('#task-card-T1 .card-time').textContent(), '<img on=1>');
        assert.equal(await page.locator('#task-card-T1 .agent-picker-label').textContent(), hostileCli);
        assert.equal(await page.locator('#task-card-T2 .card-title').textContent(), 'Ordinary task');
        assert.equal(await page.locator('#task-card-T2 .card-slug').textContent(), 'ordinary-task');
        assert.equal(await page.locator('#task-card-T3 .card-title').textContent(), hostileFallbackSlug);
        assert.equal(await page.locator('#task-card-T3 .card-slug').textContent(), hostileFallbackSlug);

        const malformedCardAudit = await page.evaluate(expectedCode => {
            const cards = Array.from(document.querySelectorAll('#task-board .task-card'));
            const card = cards.find(el => el.getAttribute('data-task-code') === expectedCode);
            if (!card) return null;
            const inlineHandlers = Array.from(card.querySelectorAll('*')).concat([card])
                .flatMap(el => Array.from(el.attributes))
                .filter(attr => attr.name.toLowerCase().startsWith('on'))
                .map(attr => attr.name);
            return {
                hasId: card.hasAttribute('id'),
                codeText: card.querySelector('.card-code')?.textContent,
                inlineHandlers,
            };
        }, hostileCode);
        assert.ok(malformedCardAudit, 'malformed-code card rendered without breaking sibling cards');
        assert.equal(malformedCardAudit.hasId, false, 'malformed task code must not emit a DOM id');
        assert.equal(malformedCardAudit.codeText, hostileCode);
        assert.deepEqual(malformedCardAudit.inlineHandlers, [], 'malformed-code card must have zero inline handlers');

        // 2. Delete flow: hostile title and fallback slug reach modal as literal text.
        await page.locator('#task-card-T1 [data-card-control="delete"]').click();
        await page.locator('#delete-task-modal.open').waitFor();
        assert.equal(await page.locator('#delete-task-code').textContent(), 'T1');
        assert.equal(await page.locator('#delete-task-title').textContent(), hostileTitle);
        assert.equal(
            await page.locator('#delete-task-title').evaluate(el => el.children.length),
            0,
            'delete modal title must remain pure text'
        );
        await page.evaluate(() => window.closeDeleteTaskModal());

        await page.locator('#task-card-T3 [data-card-control="delete"]').click();
        await page.locator('#delete-task-modal.open').waitFor();
        assert.equal(await page.locator('#delete-task-code').textContent(), 'T3');
        assert.equal(await page.locator('#delete-task-title').textContent(), hostileFallbackSlug);
        await page.evaluate(() => window.closeDeleteTaskModal());

        // 3. Repeated render / refresh preserves literal values without double escaping.
        const rendersBefore = await page.evaluate(() => window.completedBoardRenders);
        await page.evaluate(() => window.pollBoard());
        await page.waitForFunction(prev => window.completedBoardRenders > prev, rendersBefore);
        await assertNoInjection('after refresh');
        assert.equal(await page.locator('#task-card-T1 .card-title').textContent(), hostileTitle);
        assert.equal(await page.locator('#task-card-T1 .card-slug').textContent(), hostileSlug);
        assert.equal(await page.locator('#task-card-T3 .card-title').textContent(), hostileFallbackSlug);

        // 4. Dependency pill click, priority filter, keyboard focus, Start, Inspect and Agent picker.
        await page.locator('#task-card-T1 [data-card-control="dependency-T2"]').click();
        assert.equal(await page.evaluate(() => window.location.hash), '');

        const priorityFilter = page.locator('#board-priority-filter');
        await priorityFilter.selectOption('MEDIUM');
        assert.equal(await page.locator('#task-card-T2').count(), 1);
        assert.equal(await page.locator('#task-card-T1').count(), 0);

        const t2Start = page.locator('#task-card-T2 [data-card-control="start"]');
        await t2Start.focus();
        const rendersBeforeFocusPoll = await page.evaluate(() => window.completedBoardRenders);
        await page.evaluate(() => window.pollBoard());
        await page.waitForFunction(prev => window.completedBoardRenders > prev, rendersBeforeFocusPoll);
        assert.ok(
            await t2Start.evaluate(el => el === document.activeElement),
            'keyboard focus stays on ordinary Start control across refresh'
        );

        await Promise.all([
            page.waitForResponse(resp => resp.url().endsWith('/api/tasks/T2/start') && resp.request().method() === 'POST'),
            t2Start.click(),
        ]);
        assert.ok(
            actionRequests.some(req => req.pathname === '/api/tasks/T2/start'),
            'Start control still posts to /api/tasks/T2/start'
        );

        await page.locator('#task-card-T2 [data-card-control="agent-picker"]').click();
        const t2Menu = page.locator('#task-card-T2 .agent-picker-menu.open');
        await t2Menu.waitFor();
        await Promise.all([
            page.waitForResponse(resp => resp.url().endsWith('/api/tasks/T2/provider') && resp.request().method() === 'POST'),
            page.locator('#task-card-T2 .agent-picker-item', { hasText: hostileProviderName }).click(),
        ]);
        assert.ok(
            actionRequests.some(
                req => req.pathname === '/api/tasks/T2/provider'
                    && JSON.parse(req.body).provider === hostileProviderId
            ),
            'Agent picker delegates provider selection safely without inline JS interpolation'
        );

        await page.locator('#task-card-T2 [data-card-control="inspect"]').click();
        await page.locator('#log-inspector-modal.open').waitFor();
        await page.locator('#log-inspector-modal').getByTitle('Close', { exact: true }).click();

        await priorityFilter.selectOption('');
        assert.equal(await page.locator('#task-card-T1').count(), 1);
        await assertNoInjection('final state');

        assert.deepEqual(pageErrors, [], 'board script errors');
        assert.deepEqual(unexpectedRequests, [], 'unexpected requests');
    } finally {
        await browser.close();
    }
}

verifyMetadataEscaping().catch(error => {
    console.error(error);
    process.exitCode = 1;
});
