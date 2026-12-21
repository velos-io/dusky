'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const http = require('node:http');
const path = require('node:path');

const playwrightPath = process.env.PLAYWRIGHT_MODULE || 'playwright';
const { chromium } = require(playwrightPath);

const html = fs.readFileSync(path.resolve('board.html'), 'utf8');

const pendingQuestion = 'Use <img src=x onerror="window.__xssQ=1"> SQLite WAL mode?';

let taskState = [
    {
        code: 'T1',
        slug: 'wwsd-clarification',
        title: 'WWSD clarification flow',
        priority: 'HIGH',
        stage: 'IN_PROGRESS',
        status: 'DESIGN_IN_PROGRESS',
        created: '2026-12-16T09:00:00Z',
        started_at: '2026-12-16T09:05:00Z',
        last_updated: '2026-12-16T09:10:00Z',
        paused: false,
        pid: 4242,
        queued: false,
        userInput: 'REQUIRED',
        pending_question: pendingQuestion,
    },
];

let chatHistory = [
    {
        id: 'commentary-1',
        timestamp: '2026-12-16T09:06:00Z',
        kind: 'commentary',
        phase: 'design',
        author: 'operator',
        question: null,
        message: 'Always use Australian English <script>window.__xssAudit=1</script>',
        status: 'active',
        promoted_to_wwsd: false,
    },
    {
        id: 'pending-question',
        timestamp: '2026-12-16T09:10:00Z',
        kind: 'question',
        phase: 'clarification',
        author: 'agent',
        question: pendingQuestion,
        message: pendingQuestion,
        status: 'pending',
        promoted_to_wwsd: false,
    },
];

const postedAnswers = [];
const postedPromotions = [];

function readBody(req) {
    return new Promise(resolve => {
        const chunks = [];
        req.on('data', c => chunks.push(c));
        req.on('end', () => resolve(Buffer.concat(chunks).toString('utf8')));
    });
}

function startServer() {
    const server = http.createServer(async (req, res) => {
        const url = new URL(req.url, 'http://127.0.0.1');
        if (url.pathname === '/' || url.pathname === '/index.html') {
            res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
            res.end(html);
            return;
        }
        if (url.pathname.startsWith('/assets/')) {
            res.writeHead(200, { 'Content-Type': 'application/javascript; charset=utf-8' });
            res.end('');
            return;
        }
        if (url.pathname === '/api/health') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({ service: 'fixture', status: 'ok' }));
            return;
        }
        if (url.pathname === '/api/settings') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({ theme: 'dark', parallelism: 2, provider: 'gemini', available_providers: [], active_slots: 1, slots: [] }));
            return;
        }
        if (url.pathname === '/api/bin') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify([]));
            return;
        }
        if (url.pathname === '/api/tasks') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify(taskState));
            return;
        }
        if (url.pathname === '/api/tasks/T1/input' && req.method === 'GET') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({
                task_code: 'T1',
                waiting: true,
                question: pendingQuestion,
                question_id: 'qid-t286-1',
                updated_at: '2026-12-16T09:10:00Z',
            }));
            return;
        }
        if (url.pathname === '/api/tasks/T1/input' && req.method === 'POST') {
            const payload = JSON.parse(await readBody(req));
            postedAnswers.push(payload);
            taskState = [{ ...taskState[0], userInput: 'ANSWERED', pending_question: undefined }];
            chatHistory = [
                chatHistory[0],
                {
                    id: 'commentary-2',
                    timestamp: '2026-12-16T09:12:00Z',
                    kind: 'qa',
                    phase: 'clarification',
                    author: payload.operator || 'operator',
                    question: pendingQuestion,
                    message: payload.answer,
                    status: 'answered',
                    promoted_to_wwsd: Boolean(payload.promote_to_wwsd),
                },
            ];
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({
                task_code: 'T1',
                status: 'delivered',
                message: 'Answer recorded',
                promoted_to_wwsd: Boolean(payload.promote_to_wwsd),
            }));
            return;
        }
        if (url.pathname === '/api/wwsd/promote' && req.method === 'POST') {
            const payload = JSON.parse(await readBody(req));
            postedPromotions.push(payload);
            chatHistory = chatHistory.map(e => (
                e.message === payload.decision ? { ...e, promoted_to_wwsd: true } : e
            ));
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({ status: 'promoted', path: '/tmp/wwsd', already_present: false }));
            return;
        }
        if (url.pathname === '/api/tasks/T1/chat-history') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify(chatHistory));
            return;
        }
        if (url.pathname === '/api/tasks/T1/logs') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify([]));
            return;
        }
        if (url.pathname === '/api/tasks/T1/analytics') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({ total_runs: 1, total_duration_ms: 1000, phase_timings: [], latest_status: 'running' }));
            return;
        }
        if (url.pathname === '/api/tasks/T1/artifacts') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify([]));
            return;
        }
        if (url.pathname === '/api/tasks/T1/stream') {
            res.writeHead(200, { 'Content-Type': 'text/event-stream', 'Cache-Control': 'no-cache' });
            res.write('event: connected\ndata: {}\n\n');
            return;
        }
        res.writeHead(404, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ error: 'not found' }));
    });
    return new Promise(resolve => {
        server.listen(0, '127.0.0.1', () => {
            const addr = server.address();
            resolve({ server, origin: `http://127.0.0.1:${addr.port}` });
        });
    });
}

async function run() {
    const { server, origin } = await startServer();
    const browser = await chromium.launch({ headless: true });
    try {
        const page = await browser.newPage({ viewport: { width: 1280, height: 850 } });
        await page.goto(origin);

        // 1. Prominent card question callout displays safely escaped pending question.
        const cardCallout = page.locator('#task-card-T1 .card-question-callout');
        await cardCallout.waitFor({ state: 'visible' });
        assert.match(await cardCallout.textContent(), /SQLite WAL mode\?/);
        assert.equal(await page.evaluate(() => window.__xssQ), undefined);

        // 2. Open inspector: prominent question banner at top + chronological audit table below.
        await page.locator('#task-card-T1 [data-card-control="inspect"]').click();
        const banner = page.locator('#inspector-question-banner');
        await banner.waitFor({ state: 'visible' });
        assert.match(await banner.textContent(), /Agent Question Awaiting Your Answer/);
        assert.match(await banner.textContent(), /What Would Self Do\? \(WWSD\)/);
        assert.match(await banner.textContent(), /SQLite WAL mode\?/);

        const auditRows = page.locator('#inspector-chat-history-container tbody tr');
        await auditRows.first().waitFor({ state: 'visible' });
        assert.equal(await auditRows.count(), 2);
        assert.match(await auditRows.nth(0).textContent(), /Australian English/);
        assert.match(await auditRows.nth(1).textContent(), /SQLite WAL mode\?/);
        assert.equal(await page.evaluate(() => window.__xssAudit), undefined);

        // 3. Promote row 0 from the audit table to WWSD.
        await page.locator('[data-wwsd-promote-idx="0"]').click();
        await page.locator('#inspector-chat-history-container .wwsd-badge-promoted').first().waitFor({ state: 'visible' });
        assert.equal(postedPromotions.length, 1);
        assert.match(postedPromotions[0].decision, /Australian English/);

        // 4. Answer pending question via inspector banner and tick "Promote to WWSD (What Would Self Do?)".
        await banner.locator('button', { hasText: 'Answer' }).click();
        await page.locator('#answer-modal.open').waitFor({ state: 'visible' });
        assert.match(await page.locator('#answer-modal').textContent(), /Promote to WWSD \(What Would Self Do\?\)/);
        await page.locator('#answer-input-text').fill('Yes, always enable WAL mode.');
        await page.locator('#answer-promote-wwsd').check();
        await page.locator('#answer-form button[type="submit"]').click();

        await page.locator('#inspector-question-banner').waitFor({ state: 'hidden' });
        assert.equal(postedAnswers.length, 1);
        assert.equal(postedAnswers[0].answer, 'Yes, always enable WAL mode.');
        assert.equal(postedAnswers[0].promote_to_wwsd, true);

        // Both audit rows now show ✓ In WWSD
        assert.equal(await page.locator('#inspector-chat-history-container .wwsd-badge-promoted').count(), 2);
        assert.match(await page.locator('#inspector-chat-history-container tbody tr').nth(1).textContent(), /Yes, always enable WAL mode\./);
    } finally {
        await browser.close();
        server.close();
    }
}

run().catch(err => {
    console.error(err);
    process.exit(1);
});
