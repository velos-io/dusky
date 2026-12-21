const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const html = fs.readFileSync('board.html', 'utf8');
const script = html.match(/<script>([\s\S]*?)<\/script>/);
assert.ok(script, 'the board serves an inline script');

function readFixture(filename) {
    return JSON.parse(fs.readFileSync(filename, 'utf8'));
}

const question = readFixture('question.json');
const requestedQuestions = [];
const elements = new Map();
function element(id) {
    if (!elements.has(id)) {
        const classes = new Set();
        elements.set(id, {
            innerHTML: '',
            style: {},
            focus() {},
            classList: {
                add: value => classes.add(value),
                contains: value => classes.has(value),
            },
        });
    }
    return elements.get(id);
}

let board = readFixture('pending.json');
const context = vm.createContext({
    window: {},
    document: {
        getElementById: element,
        addEventListener() {},
        documentElement: { removeAttribute() {} },
    },
    Headers: Map,
    setInterval() {},
    setTimeout(callback) { callback(); },
    async fetch(path) {
        if (path.endsWith('/input')) requestedQuestions.push(path);
        const responses = {
            '/api/health': { service: 'fixture', status: 'ok' },
            '/api/settings': { slots: [] },
            '/api/bin': [],
            '/api/tasks': board,
            '/api/tasks/T1/input': question,
        };
        assert.ok(Object.hasOwn(responses, path), `unexpected request: ${path}`);
        return { ok: true, json: async () => responses[path] };
    },
});

function taskCard(code) {
    const cards = element('lane-todo').innerHTML.split('id="task-card-');
    const card = cards.find(fragment => fragment.startsWith(`${code}"`));
    assert.ok(card, `${code} should be on the board`);
    return card;
}

function checkControls(code, expected) {
    const card = taskCard(code);
    assert.equal((card.match(/Input Needed/g) || []).length, expected, `${code} badge count`);
    const actions = [...card.matchAll(/onclick="(promptTaskAnswer\('[^']+'\))"/g)];
    assert.equal(actions.length, expected, `${code} Answer action count`);
    return actions[0]?.[1];
}

const settle = () => new Promise(resolve => setImmediate(resolve));
async function verify() {
    vm.runInContext(script[1], context, { timeout: 1000 });
    await settle();

    const answer = checkControls('T1', 1);
    checkControls('T2', 0);
    checkControls('T3', 0);
    assert.deepEqual(requestedQuestions, []);

    vm.runInContext(answer, context, { timeout: 1000 });
    await settle();
    assert.deepEqual(requestedQuestions, ['/api/tasks/T1/input']);
    assert.equal(question.waiting, true);
    assert.ok(question.question_id);
    assert.equal(element('answer-task-code').value, 'T1');
    assert.equal(element('answer-question-id').value, question.question_id);
    assert.equal(element('answer-question-text').textContent, question.question);
    assert.ok(element('answer-modal').classList.contains('open'));

    board = readFixture('cleared.json');
    vm.runInContext('refreshBoard()', context, { timeout: 1000 });
    await settle();
    checkControls('T1', 0);
    checkControls('T2', 0);
    checkControls('T3', 0);
}

verify().catch(error => {
    console.error(error);
    process.exitCode = 1;
});
