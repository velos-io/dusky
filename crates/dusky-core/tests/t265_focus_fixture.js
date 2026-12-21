'use strict';

const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');

const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const origin = 'http://dusky-fixture.test';
const board = readFileSync('board.html', 'utf8');
const firstTask = {
    code: 'T1', title: 'First task', slug: 'first-task', priority: 'HIGH',
    stage: 'PENDING', status: 'BACKLOG', paused: true
};
const secondTask = { ...firstTask, code: 'T2', title: 'Second task', slug: 'second-task' };

async function verifyFocus() {
    const browser = await chromium.launch({ timeout: 10000 });
    let releaseTasks;
    try {
        const page = await browser.newPage();
        page.setDefaultTimeout(3000);
        const unexpectedRequests = [];
        const pageErrors = [];
        page.on('pageerror', error => pageErrors.push(error.message));
        let tasks = [firstTask, secondTask];
        let heldPoll;
        await page.route('**/*', async route => {
            const request = route.request();
            const url = new URL(request.url());
            if (url.origin !== origin || request.method() !== 'GET') {
                unexpectedRequests.push(request.method() + ' ' + request.url());
                await route.abort();
                return;
            }
            switch (url.pathname) {
                case '/':
                    await route.fulfill({ contentType: 'text/html', body: board });
                    break;
                case '/api/tasks': {
                    const snapshot = tasks;
                    if (heldPoll) {
                        const release = heldPoll;
                        heldPoll = undefined;
                        await release;
                    }
                    await route.fulfill({ json: snapshot });
                    break;
                }
                case '/api/health':
                    await route.fulfill({ json: { service: 'Dusky', status: 'ok' } });
                    break;
                case '/api/settings':
                    await route.fulfill({ json: {
                        theme: 'dark', provider: 'gemini', parallelism: 1,
                        active_slots: 0, slots: [], available_providers: []
                    } });
                    break;
                case '/api/bin':
                case '/api/tasks/T1/artifacts':
                case '/api/tasks/T1/logs':
                case '/api/tasks/T1/chat-history':
                    await route.fulfill({ json: [] });
                    break;
                case '/api/tasks/T1/analytics':
                    await route.fulfill({ json: null });
                    break;
                case '/api/tasks/T1/stream':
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

        // Capture the board's timer so each test can advance exactly one poll.
        await page.addInitScript(() => {
            const setInterval = window.setInterval.bind(window);
            window.setInterval = (callback, delay, ...args) => {
                if (callback.name === 'refreshBoard') {
                    window.pollBoard = () => callback(...args);
                    window.pollDelay = delay;
                    return 0;
                }
                return setInterval(callback, delay, ...args);
            };
        });
        await page.goto(origin);
        const cardAction = (code, action) =>
            page.locator('#task-card-' + code + ' [data-card-control="' + action + '"]');
        const start = cardAction('T1', 'start');
        const inspect = cardAction('T1', 'inspect');
        const priorityFilter = page.locator('#board-priority-filter');
        await start.waitFor();
        assert.equal(await page.evaluate(() => window.pollDelay), 5000, 'polling cadence');

        // Count completed renders so identical responses still have a deterministic wait.
        await page.evaluate(() => {
            const render = window.renderTasks;
            window.completedBoardRenders = 0;
            window.renderTasks = tasks => {
                render(tasks);
                window.completedBoardRenders++;
            };
        });
        async function beginPoll(nextTasks = tasks) {
            tasks = nextTasks;
            const count = await page.evaluate(() => {
                const current = window.completedBoardRenders;
                window.pollBoard();
                return current;
            });
            return () => page.waitForFunction(
                previous => window.completedBoardRenders > previous, count
            );
        }
        async function poll(nextTasks) {
            const waitForRender = await beginPoll(nextTasks);
            await waitForRender();
        }
        async function assertFocus(control, description) {
            assert.ok(await control.evaluate(el => el === document.activeElement), description);
        }

        for (const [label, control] of [['Start', start], ['Inspect', inspect]]) {
            await control.focus();
            await poll();
            await assertFocus(control, label + ' after the first unchanged poll');
            await poll();
            await assertFocus(control, label + ' after the second unchanged poll');
        }

        const updatedSecond = { ...secondTask, title: 'Second task updated' };
        await poll([firstTask, updatedSecond]);
        await assertFocus(inspect, 'Inspect after a different card updates');
        assert.equal(await page.locator('#task-card-T2 .card-title').textContent(), updatedSecond.title);

        const moved = { ...firstTask, stage: 'IN_PROGRESS', status: 'IMPLEMENT_DONE' };
        await poll([moved, updatedSecond]);
        await assertFocus(inspect, 'Inspect after its card moves');
        assert.equal(await page.locator('#lane-progress #task-card-T1').count(), 1);
        assert.equal(await page.locator('#task-card-T1 .task-status-label').textContent(), 'IMPLEMENT DONE');

        await poll([firstTask, updatedSecond]);
        await cardAction('T1', 'delete').focus();
        await poll([moved, updatedSecond]);
        assert.ok(await page.locator('#task-card-T1 [title="Cannot delete task while in progress"]').isDisabled());
        await assertFocus(inspect, 'Inspect after Delete becomes disabled');

        await start.focus();
        await poll([{ ...moved, paused: false, pid: 1234 }, updatedSecond]);
        assert.equal(await start.count(), 0);
        await assertFocus(inspect, 'Inspect after Start disappears');

        await inspect.click();
        const inspectorClose = page.locator('#log-inspector-modal').getByTitle('Close', { exact: true });
        await inspectorClose.focus();
        await poll();
        await assertFocus(inspectorClose, 'inspector focus through a board poll');
        await inspectorClose.click();

        await inspect.focus();
        await poll([updatedSecond]);
        await assertFocus(page.locator('#task-board'), 'board focus after the focused card disappears');
        assert.equal(await page.locator('#task-card-T1').count(), 0);

        await poll([firstTask, updatedSecond]);
        await start.focus();
        heldPoll = new Promise(resolve => { releaseTasks = resolve; });
        const requestStarted = page.waitForRequest(origin + '/api/tasks');
        const waitForDelayedRender = await beginPoll([moved, updatedSecond]);
        await requestStarted;
        await priorityFilter.focus();
        releaseTasks();
        await waitForDelayedRender();
        await assertFocus(priorityFilter, 'priority filter focused after the delayed poll began');
        assert.equal(await page.locator('#lane-progress #task-card-T1').count(), 1);

        const precedingCards = Array.from({ length: 16 }, (_, index) => ({
            ...firstTask, code: 'T' + (index + 10)
        }));
        await poll([...precedingCards, firstTask]);
        const lane = page.locator('#lane-todo');
        await start.evaluate(control => control.focus({ preventScroll: true }));
        await lane.evaluate(el => { el.scrollTop = 0; });
        const laneBottom = await lane.evaluate(el => el.getBoundingClientRect().bottom);
        const controlTop = await start.evaluate(el => el.getBoundingClientRect().top);
        assert.ok(controlTop > laneBottom, 'focused Start is below the lane viewport');
        const scrollBefore = await page.evaluate(() => window.scrollY);
        await poll();
        await assertFocus(start, 'off-screen Start after refresh');
        assert.equal(await lane.evaluate(el => el.scrollTop), 0, 'refresh leaves lane scroll position');
        assert.equal(await page.evaluate(() => window.scrollY), scrollBefore, 'refresh leaves page scroll position');

        assert.deepEqual(pageErrors, [], 'board script errors');
        assert.deepEqual(unexpectedRequests, [], 'unexpected requests');
    } finally {
        if (releaseTasks) releaseTasks();
        await browser.close();
    }
}

verifyFocus().catch(error => {
    console.error(error);
    process.exitCode = 1;
});
