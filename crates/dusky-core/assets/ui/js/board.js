        const THEME_OPTIONS = [
            { value: 'light', label: '☀️ Light Theme (Default)' },
            { value: 'dark', label: '🌙 Dark Theme' },
        ];

        const DEFAULT_PROVIDER_OPTIONS = [
            { value: 'gemini', label: 'Gemini (Antigravity agy)' },
            { value: 'claude', label: 'Claude (Claude Code)' },
            { value: 'openai', label: 'OpenAI (Codex CLI)' },
            { value: 'cursor', label: 'Cursor Agent' },
            { value: 'local', label: 'Local (Qwen / Ollama)' },
        ];

        const OBSERVATION_MODE_OPTIONS = [
            { value: 'off', label: 'Off — skip post-review observation phase (Default)' },
            { value: 'write-only', label: 'Write Only — record observation.md after review' },
            { value: 'create-tasks', label: 'Create Tasks — write observation.md & queue follow-up tasks' },
        ];

        window.registeredRepositories = [];

        const ARTIFACT_SORT_OPTIONS = [
            { value: 'asc', label: 'Created / Updated (Oldest First)' },
            { value: 'desc', label: 'Last Updated (Newest First)' },
            { value: 'stage', label: 'Pipeline Stage Order' },
        ];

        let openDuskySelectId = null;
        let duskySelectHighlightIndex = -1;
        const duskySelectOptionsById = {
            'board-priority-filter': BOARD_PRIORITY_OPTIONS,
            'board-status-filter': [{ value: '', label: 'All statuses' }],
            'setting-theme': THEME_OPTIONS,
            'setting-provider': DEFAULT_PROVIDER_OPTIONS,
            'setting-session-mode': SESSION_MODE_OPTIONS,
            'setting-observation-mode': OBSERVATION_MODE_OPTIONS,
            'task-repo': [],
            'artifact-sort-order': ARTIFACT_SORT_OPTIONS,
        };

        function syncDuskySelectUi(selectId, options) {
            const meta = DUSKY_SELECT_META[selectId];
            if (!meta) return;
            const list = Array.isArray(options) ? options : (duskySelectOptionsById[selectId] || []);
            duskySelectOptionsById[selectId] = list;
            const select = document.getElementById(selectId);
            const selectedValue = select ? (select.value || '') : '';
            const selectedOpt = list.find(o => o.value === selectedValue) || list[0] || { value: '', label: '' };
            const labelEl = document.getElementById(meta.labelId);
            if (labelEl) {
                labelEl.textContent = selectedOpt.label;
            }
            const menuEl = document.getElementById(meta.menuId);
            if (!menuEl) return;
            const menuHtml = list.map((opt, idx) => {
                const isSelected = opt.value === selectedValue;
                const isFocused = openDuskySelectId === selectId && idx === duskySelectHighlightIndex;
                const isDisabled = Boolean(opt.disabled);
                const cls = 'dusky-select-option' + (isSelected ? ' active' : '') + (isFocused ? ' focused' : '');
                const disabledAttr = isDisabled ? ' disabled style="opacity:0.45; cursor:not-allowed;"' : '';
                return '<button type="button" class="' + cls + '" role="option" aria-selected="' + (isSelected ? 'true' : 'false') + '" data-select-id="' + escapeHtml(selectId) + '" data-option-value="' + escapeHtml(opt.value) + '" data-option-index="' + idx + '"' + disabledAttr + '>' +
                    '<span>' + escapeHtml(opt.label) + '</span>' +
                    '<span class="dusky-select-option-check" aria-hidden="true">✓</span>' +
                '</button>';
            }).join('');
            if (menuEl.innerHTML !== menuHtml) {
                menuEl.innerHTML = menuHtml;
            }
        }

        function closeAllDuskySelects(restoreFocus) {
            const previouslyOpen = openDuskySelectId;
            openDuskySelectId = null;
            duskySelectHighlightIndex = -1;
            Object.keys(DUSKY_SELECT_META).forEach(id => {
                const meta = DUSKY_SELECT_META[id];
                const wrap = document.getElementById(meta.wrapperId);
                const trigger = document.getElementById(meta.triggerId);
                const menu = document.getElementById(meta.menuId);
                wrap?.classList?.remove('open');
                trigger?.setAttribute?.('aria-expanded', 'false');
                if (menu) menu.hidden = true;
            });
            if (restoreFocus && previouslyOpen) {
                const meta = DUSKY_SELECT_META[previouslyOpen];
                document.getElementById(meta.triggerId)?.focus?.();
            }
        }

        function openDuskySelect(selectId) {
            const meta = DUSKY_SELECT_META[selectId];
            if (!meta) return;
            closeAllDuskySelects(false);
            openDuskySelectId = selectId;
            const select = document.getElementById(selectId);
            const currentVal = select ? (select.value || '') : '';
            const opts = duskySelectOptionsById[selectId] || [];
            const activeIdx = opts.findIndex(o => o.value === currentVal);
            duskySelectHighlightIndex = activeIdx >= 0 ? activeIdx : 0;
            syncDuskySelectUi(selectId, opts);
            const wrap = document.getElementById(meta.wrapperId);
            const trigger = document.getElementById(meta.triggerId);
            const menu = document.getElementById(meta.menuId);
            wrap?.classList?.add('open');
            trigger?.setAttribute?.('aria-expanded', 'true');
            if (menu) menu.hidden = false;
        }

        function toggleDuskySelect(selectId) {
            if (openDuskySelectId === selectId) {
                closeAllDuskySelects(false);
            } else {
                openDuskySelect(selectId);
            }
        }

        function selectDuskyOption(selectId, value) {
            const opts = duskySelectOptionsById[selectId] || [];
            const chosen = opts.find(o => o.value === value);
            if (chosen && chosen.disabled) {
                return;
            }
            const select = document.getElementById(selectId);
            if (select) {
                select.value = value;
            }
            closeAllDuskySelects(true);
            syncDuskySelectUi(selectId);
            if (selectId === 'setting-theme') {
                previewTheme(value);
            }
            if (selectId === 'artifact-sort-order') {
                renderInspectorArtifactsList();
            }
            if (selectId === 'task-repo' && value) {
                handleAddTaskRepoFromSelect(value);
            }
            if (selectId && selectId.startsWith('board-')) {
                renderTasks(window.lastLoadedTasks || []);
            }
        }

        let attentionDrawerOpen = false;

        function setAttentionDrawerOpen(open) {
            attentionDrawerOpen = Boolean(open);
            const drawer = document.getElementById('attention-drawer');
            const tab = document.getElementById('attention-tab');
            if (drawer) {
                drawer.classList.toggle('open', attentionDrawerOpen);
                drawer.setAttribute('aria-hidden', attentionDrawerOpen ? 'false' : 'true');
            }
            if (tab) {
                tab.setAttribute('aria-expanded', attentionDrawerOpen ? 'true' : 'false');
            }
        }

        function toggleAttentionDrawer() {
            setAttentionDrawerOpen(!attentionDrawerOpen);
        }

        function syncAttentionDrawerChrome(attentionCount) {
            const tab = document.getElementById('attention-tab');
            const countEl = document.getElementById('attention-tab-count');
            if (countEl) countEl.textContent = String(attentionCount);
            if (tab) tab.hidden = attentionCount <= 0;
            if (attentionCount <= 0 && attentionDrawerOpen) {
                setAttentionDrawerOpen(false);
            }
        }

        function handleBoardFilterChange(selectId) {
            syncDuskySelectUi(selectId);
            renderTasks(window.lastLoadedTasks || []);
        }

        function handleDuskySelectKeydown(event, selectId) {
            const key = event.key;
            const opts = duskySelectOptionsById[selectId] || [];
            if (key === 'Escape') {
                if (openDuskySelectId === selectId) {
                    event.preventDefault();
                    closeAllDuskySelects(true);
                }
                return;
            }
            if (key === 'ArrowDown' || key === 'ArrowUp' || key === 'Home' || key === 'End') {
                event.preventDefault();
                if (openDuskySelectId !== selectId) {
                    openDuskySelect(selectId);
                    if (opts.length === 0) return;
                    if (key === 'ArrowDown') {
                        duskySelectHighlightIndex = Math.min(opts.length - 1, duskySelectHighlightIndex + 1);
                    } else if (key === 'ArrowUp') {
                        duskySelectHighlightIndex = Math.max(0, duskySelectHighlightIndex - 1);
                    } else if (key === 'Home') {
                        duskySelectHighlightIndex = 0;
                    } else if (key === 'End') {
                        duskySelectHighlightIndex = opts.length - 1;
                    }
                    syncDuskySelectUi(selectId, opts);
                    return;
                }
                if (opts.length === 0) return;
                if (key === 'ArrowDown') {
                    duskySelectHighlightIndex = (duskySelectHighlightIndex + 1) % opts.length;
                } else if (key === 'ArrowUp') {
                    duskySelectHighlightIndex = (duskySelectHighlightIndex - 1 + opts.length) % opts.length;
                } else if (key === 'Home') {
                    duskySelectHighlightIndex = 0;
                } else if (key === 'End') {
                    duskySelectHighlightIndex = opts.length - 1;
                }
                syncDuskySelectUi(selectId, opts);
                return;
            }
            if (key === 'Enter' || key === ' ') {
                event.preventDefault();
                if (openDuskySelectId === selectId) {
                    const chosen = opts[duskySelectHighlightIndex];
                    if (chosen) {
                        selectDuskyOption(selectId, chosen.value);
                    } else {
                        closeAllDuskySelects(true);
                    }
                } else {
                    openDuskySelect(selectId);
                }
            }
        }

        document.addEventListener('click', event => {
            const optBtn = event.target?.closest?.('.dusky-select-option');
            if (optBtn) {
                const selectId = optBtn.getAttribute('data-select-id');
                const optValue = optBtn.getAttribute('data-option-value') ?? '';
                if (selectId) {
                    selectDuskyOption(selectId, optValue);
                }
                return;
            }
            if (openDuskySelectId && !event.target?.closest?.('.dusky-select')) {
                closeAllDuskySelects(false);
            }
        });

        function isInspectorFullscreen() {
            const card = document.getElementById('log-inspector-card');
            return Boolean(card && card.classList && card.classList.contains('fullscreen'));
        }

        const MODAL_DISMISS_REGISTRY = [
            { id: 'docs-modal', close: () => closeDocsModal() },
            { id: 'schedules-modal', close: () => closeSchedulesModal() },
            { id: 'repos-modal', close: () => closeReposModal() },
            { id: 'finops-modal', close: () => closeFinOpsModal() },
            { id: 'delete-task-modal', close: () => closeDeleteTaskModal() },
            { id: 'bin-modal', close: () => closeBinModal() },
            { id: 'answer-modal', close: () => closeAnswerModal() },
            { id: 'rerun-modal', close: () => closeRerunModal() },
            { id: 'verdict-modal', close: () => closeVerdictModal() },
            { id: 'settings-modal', close: () => closeSettingsModal() },
            { id: 'log-inspector-modal', close: () => closeLogInspector(), isLocked: () => isInspectorFullscreen() },
            { id: 'commentary-modal', close: () => closeCommentaryModal() },
            { id: 'wwsd-preview-modal', close: () => closeWwsdPreviewModal() },
            { id: 'new-task-modal', close: () => closeNewTaskModal() },
        ];

        let modalBackdropMouseDownTarget = null;

        function handleModalBackdropMouseDown(event) {
            modalBackdropMouseDownTarget = event ? event.target : null;
        }

        function handleModalBackdropClick(event) {
            const target = event?.target;
            const startedTarget = modalBackdropMouseDownTarget;
            modalBackdropMouseDownTarget = null;
            if (!target || !target.id) return;
            if (startedTarget && startedTarget !== target) return;
            const entry = MODAL_DISMISS_REGISTRY.find(m => m.id === target.id);
            if (!entry) return;
            if (!target.classList || !target.classList.contains('open')) return;
            if (entry.isLocked && entry.isLocked()) return;
            entry.close();
        }

        function handleModalEscapeKeydown(event) {
            if (!event || event.key !== 'Escape' || event.defaultPrevented || event.isComposing) return;
            if (openDuskySelectId) return;
            for (const entry of MODAL_DISMISS_REGISTRY) {
                const el = document.getElementById(entry.id);
                if (!el || !el.classList || !el.classList.contains('open')) continue;
                if (entry.isLocked && entry.isLocked()) {
                    return;
                }
                if (typeof event.preventDefault === 'function') {
                    event.preventDefault();
                }
                entry.close();
                return;
            }
            if (attentionDrawerOpen) {
                if (typeof event.preventDefault === 'function') {
                    event.preventDefault();
                }
                setAttentionDrawerOpen(false);
            }
        }

        if (typeof document !== 'undefined' && typeof document.addEventListener === 'function') {
            document.addEventListener('mousedown', handleModalBackdropMouseDown);
            document.addEventListener('click', handleModalBackdropClick);
            document.addEventListener('keydown', handleModalEscapeKeydown);
        }

        function syncBoardStatusFilterOptions(tasks) {
            const select = document.getElementById('board-status-filter');
            if (!select) return '';
            const selected = select.value || '';
            const seen = new Set();
            const statuses = [];
            (Array.isArray(tasks) ? tasks : []).forEach(t => {
                const st = boardTaskStatus(t);
                if (!seen.has(st)) {
                    seen.add(st);
                    statuses.push(st);
                }
            });
            if (selected && !seen.has(selected)) {
                statuses.push(selected);
            }
            statuses.sort();
            const optionsHtml = '<option value="">All statuses</option>' + statuses.map(st => {
                const escaped = escapeHtml(st);
                return '<option value="' + escaped + '">' + escapeHtml(formatWorkflowStatusLabel(st)) + '</option>';
            }).join('');
            if (select.innerHTML !== optionsHtml) {
                select.innerHTML = optionsHtml;
            }
            select.value = selected;
            const customOptions = [{ value: '', label: 'All statuses' }].concat(
                statuses.map(st => ({ value: st, label: formatWorkflowStatusLabel(st) }))
            );
            syncDuskySelectUi('board-status-filter', customOptions);
            return selected;
        }

        function formatSlotAge(acquiredUnixSecs, nowUnixSecs) {
            if (
                typeof acquiredUnixSecs !== 'number'
                || !Number.isFinite(acquiredUnixSecs)
                || !Number.isInteger(acquiredUnixSecs)
                || acquiredUnixSecs < 0
            ) {
                return null;
            }
            const elapsed = nowUnixSecs - acquiredUnixSecs;
            if (!Number.isFinite(elapsed) || elapsed < 0) {
                return null;
            }
            if (elapsed < 60) {
                return elapsed + 's';
            }
            if (elapsed < 3600) {
                return Math.floor(elapsed / 60) + 'm ' + (elapsed % 60) + 's';
            }
            return Math.floor(elapsed / 3600) + 'h ' + Math.floor((elapsed % 3600) / 60) + 'm';
        }

        function taskLastUpdatedMillis(t) {
            const raw = typeof t?.last_updated === 'string' ? t.last_updated.trim() : '';
            if (!raw) return null;
            const parsed = Date.parse(raw);
            return Number.isFinite(parsed) ? parsed : null;
        }

        function compareTasksByLastUpdatedDesc(a, b) {
            const ta = taskLastUpdatedMillis(a);
            const tb = taskLastUpdatedMillis(b);
            if (ta !== null && tb !== null) {
                return tb - ta;
            }
            if (ta !== null) return -1;
            if (tb !== null) return 1;
            return 0;
        }

        function renderTasks(tasks) {
            const renderNowUnixSecs = Math.floor(Date.now() / 1000);
            const focusedControl = document.activeElement?.closest('[data-card-control]');
            const focusedCard = focusedControl?.closest('.task-card');
            const board = document.getElementById('task-board');
            const cardId = focusedCard && board?.contains(focusedCard) ? focusedCard.id : null;
            const controlId = focusedControl?.dataset.cardControl;

            window.lastLoadedTasks = Array.isArray(tasks) ? tasks : [];
            if (currentInspectorTask) {
                updateInspectorDeleteButtonState(currentInspectorTask);
                renderInspectorQuestionBanner(currentInspectorTask);
                renderInspectorStepsTable();
            }
            const lanes = {
                'TODO': { body: document.getElementById('lane-todo'), count: document.getElementById('count-todo'), items: [] },
                'IN_PROGRESS': { body: document.getElementById('lane-progress'), count: document.getElementById('count-progress'), items: [] },
                'REVIEW': { body: document.getElementById('lane-review'), count: document.getElementById('count-review'), items: [] },
                'COMPLETED': { body: document.getElementById('lane-completed'), count: document.getElementById('count-completed'), items: [] },
                'BLOCKED': { body: document.getElementById('attention-drawer-track'), count: null, items: [] }
            };

            const showArchived = Boolean(window.showArchived);
            tasks.forEach(t => {
                const laneKey = getTaskLane(t, tasks);
                if (laneKey === 'COMPLETED' && t.archived && !showArchived) {
                    return;
                }
                if (lanes[laneKey]) {
                    lanes[laneKey].items.push(t);
                } else {
                    lanes['TODO'].items.push(t);
                }
            });

            const priority = document.getElementById('board-priority-filter')?.value || '';
            syncDuskySelectUi('board-priority-filter', BOARD_PRIORITY_OPTIONS);
            const statusFilter = syncBoardStatusFilterOptions(window.lastLoadedTasks);
            const emptyFilterMessage = (priority && !statusFilter)
                ? 'No tasks match this priority'
                : (!priority && statusFilter)
                    ? 'No tasks match this workflow status'
                    : 'No tasks match the selected filters';
            Object.keys(lanes).forEach(k => {
                const l = lanes[k];
                const visibleItems = l.items.filter(t => {
                    if (priority && boardTaskPriority(t) !== priority) return false;
                    if (statusFilter && boardTaskStatus(t) !== statusFilter) return false;
                    return true;
                });
                if (k === 'TODO') {
                    visibleItems.sort((a, b) => {
                        const rawA = (a && (a.created_at || a.created)) || '';
                        const rawB = (b && (b.created_at || b.created)) || '';
                        const tsA = Date.parse(rawA.length === 10 ? (rawA + 'T00:00:00Z') : rawA);
                        const tsB = Date.parse(rawB.length === 10 ? (rawB + 'T00:00:00Z') : rawB);
                        const validA = !Number.isNaN(tsA);
                        const validB = !Number.isNaN(tsB);
                        if (validA && validB && tsA !== tsB) return tsA - tsB;
                        if (validA !== validB) return validA ? -1 : 1;
                        const numA = parseInt(String(a.code || '').replace(/^T/i, ''), 10) || 0;
                        const numB = parseInt(String(b.code || '').replace(/^T/i, ''), 10) || 0;
                        if (numA !== numB) return numA - numB;
                        return String(a.code || '').localeCompare(String(b.code || ''));
                    });
                } else {
                    visibleItems.sort(compareTasksByLastUpdatedDesc);
                }
                if (k === 'BLOCKED') {
                    syncAttentionDrawerChrome(visibleItems.length);
                    if (!l.body) return;
                    if (visibleItems.length === 0) {
                        l.body.innerHTML = '';
                        return;
                    }
                    l.body.innerHTML = visibleItems.map(t => {
                        const rawCode = String(t.code ?? '');
                        const normCode = rawCode.toUpperCase().trim();
                        const safeCode = safeTaskCode(rawCode);
                        const safeUpperCode = safeCode ? safeCode.toUpperCase() : null;
                        const escapedCodeAttr = escapeHtml(rawCode);
                        const rawSlug = String(t.slug ?? '');
                        const displayTitle = String(t.title || rawSlug);
                        const escapedDisplayTitle = escapeHtml(displayTitle);
                        const escapedSlug = escapeHtml(rawSlug);
                        const prio = boardTaskPriority(t);
                        const prioClass = ['HIGH', 'MEDIUM', 'LOW'].includes(prio) ? ' priority-' + prio : '';
                        const isPaused = !isWorkflowCompleted(t)
                            && (t.paused !== false || !t.pid);
                        const isRunning = !isWorkflowCompleted(t) && !t.paused && Boolean(t.pid);
                        const deps = Array.isArray(t.blocked_by) ? t.blocked_by : [];
                        const unsatisfiedDeps = getTaskUnresolvedDeps(t, tasks);
                        const isBlocked = unsatisfiedDeps.length > 0;
                        const failureStatus = (t.status || '').toUpperCase().trim();
                        const isFailed = ['FAILED', 'VERIFY_FAIL', 'QUALITY_GATE_FAIL', 'TIMED_OUT'].includes(failureStatus);
                        const failedGate = failureStatus === 'QUALITY_GATE_FAIL' ? 'review' : 'verify';
                        const rawRepoIdForBind = typeof t.repo_id === 'string' ? t.repo_id.trim() : '';
                        const safeRepoArg = rawRepoIdForBind
                            ? (', \'' + rawRepoIdForBind.replace(/[^A-Za-z0-9_-]/g, '') + '\'')
                            : '';
                        const bindStartAction = safeCode
                            ? 'onclick="startTask(\'' + safeCode + '\'' + safeRepoArg + ')"'
                            : 'data-card-action="start" data-task-code="' + escapedCodeAttr + '"';
                        const bindAnswerAction = safeCode
                            ? 'onclick="promptTaskAnswer(\'' + safeCode + '\'' + safeRepoArg + ')"'
                            : 'data-card-action="answer" data-task-code="' + escapedCodeAttr + '"';
                        const bindInspectAction = safeCode
                            ? 'onclick="openLogInspector(\'' + safeCode + '\'' + safeRepoArg + ')"'
                            : 'data-card-action="inspect" data-task-code="' + escapedCodeAttr + '"';
                        let actionBtns = '';
                        if (t.userInput === 'REQUIRED') {
                            actionBtns += '<button type="button" class="btn-card-action" style="background:#f59e0b; color:#0f172a; font-weight:600;" data-card-control="answer" ' + bindAnswerAction + ' title="Answer agent clarification">💬 Answer</button>';
                        } else if (isFailed && !isRunning) {
                            actionBtns += '<button type="button" class="btn-card-action btn-card-retry" data-card-control="retry-' + failedGate + '" data-card-action="retry" data-gate="' + failedGate + '" data-task-code="' + escapedCodeAttr + '" title="Retry failed gate">↺ Retry</button>';
                        }
                        actionBtns += '<button type="button" class="btn-card-action btn-secondary" data-card-control="commentary" data-card-action="commentary" data-task-code="' + escapedCodeAttr + '" title="Steering commentary">💬</button>';
                        actionBtns += '<button type="button" class="btn-card-action btn-secondary" data-card-control="inspect" ' + bindInspectAction + ' title="Inspect">📜</button>';
                        const repoIdStr = rawRepoIdForBind;
                        const repoDataAttr = repoIdStr ? ' data-repo-id="' + escapeHtml(repoIdStr) + '"' : '';
                        const cardIdAttr = safeUpperCode ? ' id="task-card-' + safeUpperCode + '"' : '';
                        const status = boardTaskStatus(t);
                        const statusBadge = '<span class="priority-badge task-status-label" style="background:var(--bg-elevated); color:var(--text-dim);">' + escapeHtml(formatWorkflowStatusLabel(status)) + '</span>';
                        return '<div class="task-card" role="listitem"' + cardIdAttr + ' data-task-code="' + escapedCodeAttr + '"' + repoDataAttr + '>'
                            + '<div class="card-header"><span class="card-code">' + escapedCodeAttr + '</span><span class="priority-badge' + prioClass + '">' + escapeHtml(prio) + '</span></div>'
                            + '<div class="card-title">' + escapedDisplayTitle + '</div>'
                            + '<div style="margin:0.35rem 0;">' + statusBadge + '</div>'
                            + '<div class="card-actions" style="margin-top:0.5rem; display:flex; flex-wrap:wrap; gap:0.35rem;">' + actionBtns + '</div>'
                            + '</div>';
                    }).join('');
                    return;
                }
                if (l.count) l.count.textContent = visibleItems.length;
                if (l.items.length === 0) {
                    l.body.innerHTML = '<div class="empty-placeholder">No tasks in ' + (k === 'TODO' ? 'to do' : k.toLowerCase().replace('_', ' ')) + '</div>';
                } else if (visibleItems.length === 0) {
                    l.body.innerHTML = '<div class="empty-placeholder">' + emptyFilterMessage + '</div>';
                } else {
                    l.body.innerHTML = visibleItems.map(t => {
                        const rawCode = String(t.code ?? '');
                        const normCode = rawCode.toUpperCase().trim();
                        const safeCode = safeTaskCode(rawCode);
                        const safeUpperCode = safeCode ? safeCode.toUpperCase() : null;
                        const escapedCodeAttr = escapeHtml(rawCode);
                        const rawSlug = String(t.slug ?? '');
                        const displayTitle = String(t.title || rawSlug);
                        const escapedDisplayTitle = escapeHtml(displayTitle);
                        const escapedSlug = escapeHtml(rawSlug);
                        const prio = boardTaskPriority(t);
                        const prioClass = ['HIGH', 'MEDIUM', 'LOW'].includes(prio) ? ' priority-' + prio : '';
                        const isPaused = !isWorkflowCompleted(t)
                            && (t.paused !== false || !t.pid);
                        const isRunning = !isWorkflowCompleted(t) && !t.paused && Boolean(t.pid);

                        const deps = Array.isArray(t.blocked_by) ? t.blocked_by : [];
                        const unsatisfiedDeps = getTaskUnresolvedDeps(t, tasks);
                        const isBlocked = unsatisfiedDeps.length > 0;
                        const failureStatus = (t.status || '').toUpperCase().trim();
                        const isFailed = ['FAILED', 'VERIFY_FAIL', 'QUALITY_GATE_FAIL', 'TIMED_OUT'].includes(failureStatus);
                        const failedGate = failureStatus === 'QUALITY_GATE_FAIL' ? 'review' : 'verify';

                        const {
                            bindStartAction,
                            bindAnswerAction,
                            bindInspectAction,
                            bindPauseGracefulAction,
                        } = buildCardActionBindings(safeCode, escapedCodeAttr, t.repo_id);

                        let actionBtns = '';
                        if (t.queued) {
                            actionBtns += '<button type="button" class="btn-card-action btn-secondary" data-card-control="cancel-queue" data-card-action="cancel-queue" data-task-code="' + escapedCodeAttr + '">Cancel queue</button>';
                        } else if (isBlocked && !isRunning) {
                            actionBtns += '<button type="button" class="btn-card-action" data-card-control="start" ' + bindStartAction + ' title="Queue task (waits on prerequisite(s): ' + escapeHtml(unsatisfiedDeps.join(', ')) + ')">⏳ Queue</button>';
                        } else if (isFailed && !isRunning) {
                            actionBtns += '<button type="button" class="btn-card-action btn-card-retry" data-card-control="retry-' + failedGate + '" data-card-action="retry" data-gate="' + failedGate + '" data-task-code="' + escapedCodeAttr + '" title="Retry failed gate and resume execution">↺ Retry</button>';
                            actionBtns += '<button type="button" class="btn-card-action btn-secondary" style="color:#10b981;" data-card-control="accept-failed-gate-' + failedGate + '" data-card-action="override-verdict" data-gate="' + failedGate + '" data-verdict="pass" data-task-code="' + escapedCodeAttr + '" title="Accept with minor notes / override failed gate">✓ Pass ' + (failedGate === 'review' ? 'Review' : 'Verify') + '</button>';
                        } else if (isRunning) {
                            actionBtns += '<button type="button" class="btn-card-action btn-secondary" data-card-control="pause-graceful" ' + bindPauseGracefulAction + ' title="Pause after current phase">⏸</button>';
                            actionBtns += '<button type="button" class="btn-card-action btn-secondary" data-card-control="pause-immediate" data-card-action="pause-immediate" data-task-code="' + escapedCodeAttr + '" title="Pause immediately">⏹</button>';
                        } else if (k === 'REVIEW') {
                            actionBtns += '<button type="button" class="btn-card-action" style="background:#10b981; color:#fff;" data-card-control="approve-review" data-card-action="override-verdict" data-gate="review" data-verdict="pass" data-task-code="' + escapedCodeAttr + '" title="Approve review and promote">✅</button>';
                            actionBtns += '<button type="button" class="btn-card-action btn-secondary" style="color:#ef4444;" data-card-control="reject-review" data-card-action="override-verdict" data-gate="review" data-verdict="fail" data-task-code="' + escapedCodeAttr + '" title="Reject review and request rework">❌</button>';
                        } else if (k !== 'COMPLETED') {
                            actionBtns += '<button type="button" class="btn-card-action" data-card-control="start" ' + bindStartAction + '>▶ Start</button>';
                        }
                        if (k === 'COMPLETED') {
                            if (t.archived) {
                                actionBtns += '<button type="button" class="btn-card-action btn-secondary" data-card-control="unarchive" data-card-action="unarchive" data-task-code="' + escapedCodeAttr + '" title="Unarchive task to active completed list">📤 Unarchive</button>';
                            } else {
                                actionBtns += '<button type="button" class="btn-card-action btn-secondary" data-card-control="archive" data-card-action="archive" data-task-code="' + escapedCodeAttr + '" title="Archive completed task">📦</button>';
                            }
                        }
                        actionBtns += '<button type="button" class="btn-card-action btn-secondary" data-card-control="commentary" data-card-action="commentary" data-task-code="' + escapedCodeAttr + '" title="Inject steering guidance">💬</button>';
                        actionBtns += '<button type="button" class="btn-card-action btn-secondary" data-card-control="inspect" ' + bindInspectAction + ' title="Inspect phase logs & analytics">📜</button>';
                        const cannotDeleteCard = k === 'IN_PROGRESS' || isRunning;
                        if (cannotDeleteCard) {
                            actionBtns += '<button type="button" class="btn-card-action btn-secondary" disabled style="color:#ef4444; opacity:0.35; cursor:not-allowed;" title="Cannot delete task while in progress"><svg class="ui-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 6h18M9 6V4h6v2M5 6l1 14h12l1-14M10 10v6M14 10v6"/></svg></button>';
                        } else {
                            actionBtns += '<button type="button" class="btn-card-action btn-secondary" style="color:#ef4444;" data-card-control="delete" data-card-action="delete" data-task-code="' + escapedCodeAttr + '" data-task-title="' + escapedDisplayTitle + '" title="Delete task"><svg class="ui-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 6h18M9 6V4h6v2M5 6l1 14h12l1-14M10 10v6M14 10v6"/></svg></button>';
                        }

                        let inputBadge = '';
                        let questionCalloutHtml = '';
                        if (t.userInput === 'REQUIRED') {
                            inputBadge = '<span class="callout-pill callout-pill-attn">ATTN</span>';
                            actionBtns = '<button type="button" class="btn-card-action" style="background:#f59e0b; color:#0f172a; font-weight:600;" data-card-control="answer" ' + bindAnswerAction + ' title="Answer agent clarification">💬 Answer</button>' + actionBtns;
                            const pendingQ = (typeof t.pending_question === 'string' && t.pending_question.trim())
                                ? t.pending_question.trim()
                                : 'Agent is awaiting your decision or guidance to resume.';
                            questionCalloutHtml = '<div class="card-question-callout">'
                                + '<div class="card-question-callout-header">'
                                + '<span style="display:inline-flex; align-items:center; gap:0.4rem;"><span class="callout-pill callout-pill-attn">ATTN</span><span>Agent Question</span></span>'
                                + '<button type="button" class="btn-card-action" style="background:#f59e0b; color:#0f172a; font-weight:700; padding:0.2rem 0.55rem; font-size:0.72rem;" data-card-control="answer-callout" data-card-action="answer" data-task-code="' + escapedCodeAttr + '" title="Answer agent question">Answer Now</button>'
                                + '</div>'
                                + '<div class="card-question-callout-text">' + escapeHtml(pendingQ) + '</div>'
                                + '</div>';
                        }
                        let errorCalloutHtml = '';
                        if (isFailed && !isRunning) {
                            const errMsg = failureStatus === 'VERIFY_FAIL'
                                ? 'Verify gate failed — review logs or retry.'
                                : failureStatus === 'QUALITY_GATE_FAIL'
                                    ? 'Review gate failed — inspect findings or retry.'
                                    : failureStatus === 'TIMED_OUT'
                                        ? 'Stage execution timed out.'
                                        : 'Stage execution failed — inspect logs.';
                            errorCalloutHtml = '<div class="card-error-callout">'
                                + '<div class="card-error-callout-header">'
                                + '<span style="display:inline-flex; align-items:center; gap:0.4rem;"><span class="callout-pill callout-pill-error">ERROR</span><span>' + escapeHtml(failureStatus.replace(/_/g, ' ')) + '</span></span>'
                                + '</div>'
                                + '<div class="card-error-callout-text">' + escapeHtml(errMsg) + '</div>'
                                + '</div>';
                        }

                        let pidBadge = '';
                        if (!isPaused && t.pid) {
                            const pidText = escapeHtml(t.pid);
                            pidBadge = '<span class="priority-badge" style="display:inline-flex; align-items:center; line-height:1.1; white-space:nowrap; background:rgba(6,182,212,0.18); color:#06b6d4; border:1px solid rgba(6,182,212,0.5);" title="PID: ' + pidText + '" aria-label="PID ' + pidText + '">' + pidText + '</span>';
                        }

                        let slotAgeBadge = '';
                        if (!isPaused && t.pid && !t.queued) {
                            const slotAge = formatSlotAge(t.slot_acquired_at_unix_secs, renderNowUnixSecs);
                            if (slotAge !== null) {
                                const ageText = escapeHtml(slotAge);
                                slotAgeBadge = '<span class="priority-badge task-slot-age" style="display:inline-flex; align-items:center; line-height:1.1; white-space:nowrap; background:rgba(14,165,233,0.16); color:#38bdf8; border:1px solid rgba(56,189,248,0.45);" title="Slot age: ' + ageText + ' (elapsed occupancy of the active execution slot)" aria-label="Slot age ' + ageText + '">' + ageText + '</span>';
                            }
                        }

                        let pausedBadge = '';
                        if (isPaused && !t.queued && k !== 'TODO') {
                            pausedBadge = '<span class="priority-badge" style="background:rgba(245,158,11,0.2); color:#f59e0b; border:1px solid rgba(245,158,11,0.4);">⏸ Paused</span>';
                        }

                        let blockedBadge = '';
                        if (isBlocked) {
                            blockedBadge = '<span class="priority-badge" style="background:rgba(239,68,68,0.2); color:#f87171; border:1px solid rgba(239,68,68,0.4);" title="Blocked by prerequisite(s): ' + escapeHtml(unsatisfiedDeps.join(', ')) + '">🔒 Blocked</span>';
                        }

                        let archivedBadge = '';
                        if (t.archived) {
                            archivedBadge = '<span class="priority-badge" style="background:rgba(100,116,139,0.25); color:var(--text-dim); border:1px solid var(--border);" title="Archived completed task">📦 Archived</span>';
                        }

                        let parentBadge = '';
                        const parentCodeRaw = typeof t.parent_code === 'string' ? t.parent_code.trim().toUpperCase() : '';
                        if (parentCodeRaw) {
                            parentBadge = '<span class="priority-badge parent-epic-badge" style="background:rgba(99,102,241,0.16); color:#818cf8; border:1px solid rgba(99,102,241,0.4); cursor:pointer;" data-card-action="scroll-dependency" data-dep-code="' + escapeHtml(parentCodeRaw) + '" title="Child of initiative ' + escapeHtml(parentCodeRaw) + '">↳ ' + escapeHtml(parentCodeRaw) + '</span>';
                        }

                        const childTasks = tasks.filter(other => typeof other.parent_code === 'string' && other.parent_code.trim().toUpperCase() === normCode);
                        let epicProgressHtml = '';
                        if (childTasks.length > 0) {
                            const doneChildren = childTasks.filter(c => isDepSatisfied(c.code, tasks)).length;
                            const pct = Math.round((doneChildren / childTasks.length) * 100);
                            epicProgressHtml = '<div class="epic-progress-wrap" style="margin:0.4rem 0 0.25rem; font-size:0.72rem; color:var(--text-dim);">'
                                + '<div style="display:flex; justify-content:space-between; margin-bottom:0.2rem;"><span>Initiative progress</span><span><strong>' + doneChildren + ' / ' + childTasks.length + '</strong> complete (' + pct + '%)</span></div>'
                                + '<div style="height:5px; background:var(--bg-elevated); border-radius:999px; overflow:hidden; border:1px solid var(--border);"><div style="height:100%; width:' + pct + '%; background:#10b981; transition:width 0.25s ease;"></div></div>'
                                + '</div>';
                        }

                        let depHtml = '';
                        if (deps.length > 0) {
                            const visibleDeps = deps.length > 4 ? deps.slice(0, 4) : deps;
                            const hiddenDepsCount = deps.length > 4 ? (deps.length - 4) : 0;
                            let pills = visibleDeps.map(dep => {
                                const depStr = String(dep ?? '');
                                const escapedDep = escapeHtml(depStr);
                                const satisfied = isDepSatisfied(depStr, tasks, t);
                                const icon = satisfied ? '✓' : '🔒';
                                const cls = satisfied ? 'satisfied' : 'unsatisfied';
                                const depTitle = satisfied ? 'Prerequisite ' + depStr + ' satisfied' : 'Prerequisite ' + depStr + ' pending completion';
                                return '<button type="button" class="dep-pill ' + cls + '" title="' + escapeHtml(depTitle) + '" data-card-control="dependency-' + escapedDep + '" data-card-action="scroll-dependency" data-dep-code="' + escapedDep + '">🔗 ' + escapedDep + ' ' + icon + '</button>';
                            }).join('');
                            if (hiddenDepsCount > 0) {
                                const allDepsStr = deps.map(d => String(d ?? '')).join(', ');
                                pills += '<span class="dep-pill dep-pill-overflow" style="cursor:default;" title="All ' + deps.length + ' dependencies: ' + escapeHtml(allDepsStr) + '">... (+' + hiddenDepsCount + ')</span>';
                            }
                            depHtml = '<div class="dep-container"><span style="color:var(--text-dim); font-size:0.7rem;">depends on:</span> ' + pills + '</div>';
                        }

                        const cliOverride = typeof t.cli_override === 'string' ? t.cli_override : '';
                        const hasOverride = Boolean(cliOverride.trim());
                        const defaultProv = String(window.currentDefaultProvider || 'gemini');
                        const menuOpenClass = (window.openAgentMenuTaskCode === normCode) ? 'open' : '';
                        let menuItemsHtml = '<button type="button" class="agent-picker-item ' + (!hasOverride ? 'active' : '') + '" data-card-control="provider-default" data-card-action="set-provider" data-task-code="' + escapedCodeAttr + '" data-provider-id="">' +
                            '<span>Default (' + escapeHtml(defaultProv) + ')</span>' +
                            (!hasOverride ? '<span>✓</span>' : '') +
                        '</button>';
                        if (Array.isArray(window.availableProviders)) {
                            menuItemsHtml += window.availableProviders.map(p => {
                                const providerId = String(p.id ?? '');
                                const escapedProviderId = escapeHtml(providerId);
                                const isSel = hasOverride && cliOverride.toLowerCase() === providerId.toLowerCase();
                                const disabledAttr = p.accessible ? '' : 'disabled';
                                const suffix = p.accessible ? '' : ' (unavailable)';
                                return '<button type="button" class="agent-picker-item ' + (isSel ? 'active' : '') + '" ' + disabledAttr + ' data-card-control="provider-' + escapedProviderId + '" data-card-action="set-provider" data-task-code="' + escapedCodeAttr + '" data-provider-id="' + escapedProviderId + '">' +
                                    '<span>' + escapeHtml(p.name) + suffix + '</span>' +
                                    (isSel ? '<span>✓</span>' : '') +
                                '</button>';
                            }).join('');
                        }
                        const chosenLabelHtml = hasOverride
                            ? '<span class="agent-picker-label">' + escapeHtml(cliOverride) + '</span>'
                            : '';
                        const btnTitle = hasOverride
                            ? 'Agent CLI override: ' + cliOverride + ' (click to change)'
                            : 'Choose Agent CLI (using default: ' + defaultProv + ')';
                        const finopsCardBtnHtml = '<button type="button" class="agent-picker-btn finops-card-btn" data-card-control="finops" data-card-action="finops" data-task-code="' + escapedCodeAttr + '" title="FinOps token &amp; cost breakdown" aria-label="FinOps token and cost breakdown for ' + escapedCodeAttr + '"><svg class="ui-icon" style="width:13px;height:13px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M14.8 9a2.5 2.5 0 0 0-2.3-1.5h-1a2 2 0 0 0 0 4h1a2 2 0 0 1 0 4h-1a2.5 2.5 0 0 1-2.3-1.5M12 6v1.5M12 16.5V18"/></svg></button>';
                        const agentPickerHtml = finopsCardBtnHtml + '<div class="agent-picker-wrap">' +
                            '<button type="button" class="agent-picker-btn ' + (hasOverride ? 'has-override' : '') + '" data-card-control="agent-picker" data-card-action="toggle-agent-menu" data-task-code="' + escapedCodeAttr + '" title="' + escapeHtml(btnTitle) + '">' +
                                '<span>🤖</span>' + chosenLabelHtml +
                            '</button>' +
                            '<div class="agent-picker-menu ' + menuOpenClass + '" data-task="' + escapeHtml(normCode) + '">' +
                                menuItemsHtml +
                            '</div>' +
                        '</div>';

                        const rawCreatedSource = (typeof t.created_at === 'string' && t.created_at.trim()) ? t.created_at.trim() : (typeof t.created === 'string' ? t.created.trim() : '');
                        const createdDateStr = rawCreatedSource ? formatLocalDate(rawCreatedSource) : '';
                        const createdFullStr = rawCreatedSource ? formatIsoTimestamp(rawCreatedSource) : '';
                        const rawStarted = typeof t.started_at === 'string' ? t.started_at.trim() : '';
                        const rawUpdated = typeof t.last_updated === 'string' ? t.last_updated.trim() : '';

                        let cardDateHtml = '';
                        if (k === 'TODO') {
                            if (createdDateStr) {
                                cardDateHtml = '<span class="card-time" title="' + escapeHtml('Created: ' + createdFullStr) + '">' + escapeHtml(createdDateStr) + '</span>';
                            }
                        } else if (k === 'COMPLETED') {
                            const compSource = rawUpdated || rawStarted || rawCreatedSource;
                            const compDateStr = compSource ? formatLocalDate(compSource) : '';
                            const compTitle = compSource
                                ? ('Completed: ' + formatIsoTimestamp(compSource) + (createdFullStr ? ' (Created: ' + createdFullStr + ')' : ''))
                                : 'Completed date';
                            if (compDateStr) {
                                cardDateHtml = '<span class="card-time" title="' + escapeHtml(compTitle) + '">' + escapeHtml(compDateStr) + '</span>';
                            }
                        } else {
                            const createdMs = rawCreatedSource ? Date.parse(rawCreatedSource.length === 10 ? (rawCreatedSource + 'T00:00:00Z') : rawCreatedSource) : NaN;
                            let ageLabel = '';
                            if (!Number.isNaN(createdMs)) {
                                const ageSecs = Math.max(0, Math.floor((Date.now() - createdMs) / 1000));
                                if (ageSecs < 60) ageLabel = '<1m';
                                else if (ageSecs < 3600) ageLabel = Math.floor(ageSecs / 60) + 'm';
                                else if (ageSecs < 86400) ageLabel = Math.floor(ageSecs / 3600) + 'h';
                                else ageLabel = Math.floor(ageSecs / 86400) + 'd';
                            }
                            const ageTitle = 'Age: ' + (ageLabel || '-')
                                + (createdFullStr ? ' (Created: ' + createdFullStr + ')' : '')
                                + (rawStarted ? ' • Started: ' + formatIsoTimestamp(rawStarted) : '');
                            if (ageLabel) {
                                cardDateHtml = '<span class="card-time" title="' + escapeHtml(ageTitle) + '" aria-label="Age ' + escapeHtml(ageLabel) + '">' + escapeHtml(ageLabel) + '</span>';
                            } else if (createdDateStr) {
                                cardDateHtml = '<span class="card-time" title="' + escapeHtml('Created: ' + createdFullStr) + '">' + escapeHtml(createdDateStr) + '</span>';
                            }
                        }
                        const status = boardTaskStatus(t);
                        const statusBadge = '<span class="priority-badge task-status-label" title="Workflow status" style="background:var(--bg-elevated); color:var(--text-dim); white-space:normal;">' + escapeHtml(formatWorkflowStatusLabel(status)) + '</span>';
                        const isReady = status === 'PENDING' || status === 'BACKLOG';
                        const awaitingDeps = t.queued && (
                            t.queue_state === 'queued_awaiting_prerequisites'
                            || (Array.isArray(t.unresolved_prerequisites) && t.unresolved_prerequisites.length > 0)
                        );
                        const intakeLabel = t.queued
                            ? ('⏳ Queued #' + String(t.queue_position ?? '') + (awaitingDeps ? ' · awaiting deps' : ''))
                            : (isReady ? 'Ready' : 'Created');
                        const queueHoldTitle = (t.queued && typeof t.queue_hold_reason === 'string' && t.queue_hold_reason.trim())
                            ? t.queue_hold_reason.trim()
                            : (t.queued ? 'Waiting for an execution slot; first in, first out' : (isReady ? 'Eligible for automatic queue execution' : 'Awaiting Start; excluded from automatic queue execution'));
                        const intakeBadge = k === 'TODO'
                            ? '<span class="priority-badge" style="background:var(--bg-elevated); color:var(--text-dim);" title="' + escapeHtml(queueHoldTitle) + '">' + escapeHtml(intakeLabel) + '</span>'
                            : '';
                        const isSlotAssigned = isRunning && !t.queued;
                        const cardStateClass = t.queued
                            ? ' queued-card'
                            : isSlotAssigned
                                ? ' in-progress-card'
                                : k === 'COMPLETED'
                                    ? ' completed-card'
                                    : '';
                        const repoIdStr = typeof t.repo_id === 'string' ? t.repo_id.trim() : '';
                        const repoNameStr = typeof t.repo_name === 'string' ? t.repo_name.trim() : '';
                        const hasRepoColor = typeof t.repo_color_index === 'number' && Number.isFinite(t.repo_color_index);
                        const repoColorIdx = hasRepoColor ? ((t.repo_color_index % 7) + 7) % 7 : null;
                        const repoAccentClass = repoColorIdx !== null ? (' repo-accent-' + repoColorIdx) : '';
                        const scopedReposList = Array.isArray(t.scoped_repos) ? t.scoped_repos : [];
                        let repoBadgeHtml = '';
                        if (scopedReposList.length > 1) {
                            const visibleScoped = scopedReposList.slice(0, 2);
                            const extraScoped = scopedReposList.length - visibleScoped.length;
                            const pills = visibleScoped.map((sr, sIdx) => {
                                const srColor = ((Number(sr.color_index || 0) % 7) + 7) % 7;
                                const srName = String(sr.name || sr.path || '');
                                const srRole = sIdx === 0 ? 'Primary repository: ' : 'Scoped repository: ';
                                return '<span class="repo-badge" title="' + escapeHtml(srRole + srName + (sr.path ? (' (' + sr.path + ')') : '')) + '"><span class="repo-swatch" style="background:var(--repo-pastel-' + srColor + ');"></span>' + escapeHtml(srName) + '</span>';
                            }).join('');
                            const moreHtml = extraScoped > 0
                                ? '<span class="repo-badge" title="All scoped repositories: ' + escapeHtml(scopedReposList.map(r => r.name || r.path).join(', ')) + '">+' + extraScoped + '</span>'
                                : '';
                            repoBadgeHtml = '<span class="repo-badge-group">' + pills + moreHtml + '</span>';
                        } else if (repoNameStr) {
                            repoBadgeHtml = '<span class="repo-badge" title="Repository: ' + escapeHtml(repoNameStr) + '"><span class="repo-swatch" style="background:var(--repo-pastel-' + (repoColorIdx !== null ? repoColorIdx : 0) + ');"></span>' + escapeHtml(repoNameStr) + '</span>';
                        }
                        const worktreeBadgeHtml = renderWorktreeBadgeHtml(t);
                        const repoDataAttr = repoIdStr ? ' data-repo-id="' + escapeHtml(repoIdStr) + '"' : '';
                        const cardIdAttr = safeUpperCode ? ' id="task-card-' + safeUpperCode + '"' : '';
                        return `
                            <div class="task-card${cardStateClass}${repoAccentClass}"${cardIdAttr} data-task-code="${escapedCodeAttr}"${repoDataAttr}>
                                <div class="card-header">
                                    <div style="display:flex; align-items:center; gap:0.35rem; min-width:0; flex-wrap:wrap;">
                                        <span class="card-code">${escapedCodeAttr}</span>
                                        ${repoBadgeHtml}
                                        ${worktreeBadgeHtml}
                                    </div>
                                    <div style="display:flex; gap:0.25rem; align-items:center;">
                                        ${parentBadge}
                                        ${intakeBadge}
                                        ${pidBadge}
                                        ${slotAgeBadge}
                                        ${blockedBadge}
                                        ${pausedBadge}
                                        ${archivedBadge}
                                        ${inputBadge}
                                        <span class="priority-badge${prioClass}">${escapeHtml(prio)}</span>
                                        ${agentPickerHtml}
                                    </div>
                                </div>
                                <div class="card-title">${escapedDisplayTitle}</div>
                                ${errorCalloutHtml}
                                ${questionCalloutHtml}
                                <div style="margin:0.35rem 0;">${statusBadge}</div>
                                <div class="card-slug">${escapedSlug}</div>
                                ${epicProgressHtml}
                                ${depHtml}
                                <div class="card-footer">
                                    <div class="card-dates">
                                        ${cardDateHtml}
                                    </div>
                                    <div class="card-actions">
                                        ${actionBtns}
                                    </div>
                                </div>
                            </div>
                        `;
                    }).join('');
                }
            });

            restoreCardFocusIfLostToBody(cardId, controlId, board);
        }

