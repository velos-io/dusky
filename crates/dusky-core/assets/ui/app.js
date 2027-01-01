        function duskyFetch(path, options = {}) {
            const headers = new Headers(options.headers);
            headers.set('X-Dusky-Intent', '1');
            return fetch(path, { ...options, headers, mode: 'same-origin' });
        }

        let newTaskModalMode = 'task';

        function switchNewTaskTab(mode) {
            newTaskModalMode = mode === 'scheduled' ? 'scheduled' : 'task';
            const isSched = newTaskModalMode === 'scheduled';
            const tabOnce = document.getElementById('tab-new-task-once');
            const tabSched = document.getElementById('tab-new-task-scheduled');
            if (tabOnce) {
                tabOnce.classList.toggle('active', !isSched);
                tabOnce.setAttribute('aria-selected', String(!isSched));
            }
            if (tabSched) {
                tabSched.classList.toggle('active', isSched);
                tabSched.setAttribute('aria-selected', String(isSched));
            }
            const schedBox = document.getElementById('schedule-config-group');
            const blockedGroup = document.getElementById('task-blocked-by-group');
            const modalTitle = document.getElementById('new-task-modal-title');
            const submitBtn = document.getElementById('new-task-submit-btn');
            if (schedBox) schedBox.hidden = !isSched;
            if (blockedGroup) blockedGroup.hidden = isSched;
            if (modalTitle) modalTitle.textContent = isSched ? 'Create Scheduled Task' : 'Create New Task';
            if (submitBtn) submitBtn.textContent = isSched ? 'Create Schedule' : 'Create Task';
            if (isSched) updateScheduleCadenceFields();
            updateNewTaskWorktreeVisibility();
        }

        function slugifyForWorktree(title) {
            const raw = String(title || '').trim().toLowerCase()
                .replace(/[^a-z0-9]+/g, '-')
                .replace(/^-+|-+$/g, '');
            return (raw || 'task').slice(0, 48);
        }

        function resolveNewTaskPrimaryRepoId() {
            const repoGroup = document.getElementById('task-repo-group');
            if (repoGroup && !repoGroup.hidden && Array.isArray(window.selectedNewTaskRepoIds) && window.selectedNewTaskRepoIds.length > 0) {
                return String(window.selectedNewTaskRepoIds[0]);
            }
            const repos = Array.isArray(window.registeredRepositories) ? window.registeredRepositories : [];
            const def = repos.find(r => r.selected) || repos[0];
            return def ? String(def.id) : '';
        }

        function updateNewTaskWorktreeVisibility() {
            const wtGroup = document.getElementById('task-worktree-group');
            if (wtGroup) wtGroup.hidden = newTaskModalMode === 'scheduled';
            const modeEl = document.getElementById('task-worktree-mode');
            const mode = (modeEl?.value || 'main').toLowerCase();
            const isNonMain = mode !== 'main' && newTaskModalMode !== 'scheduled';
            const newNameGroup = document.getElementById('task-worktree-new-name');
            const existingGroup = document.getElementById('task-worktree-existing');
            const optsGroup = document.getElementById('task-worktree-options-group');
            if (newNameGroup) newNameGroup.hidden = mode !== 'new';
            if (existingGroup) existingGroup.hidden = mode !== 'existing';
            if (optsGroup) optsGroup.hidden = !isNonMain;
        }

        function loadNewTaskWorktreeOptions() {
            const repoId = resolveNewTaskPrimaryRepoId();
            const existingSelect = document.getElementById('task-worktree-existing');
            if (!existingSelect) return;
            if (!repoId) {
                existingSelect.innerHTML = '<option value="">Select a repository first</option>';
                return;
            }
            return duskyFetch('/api/repositories/' + encodeURIComponent(repoId) + '/worktrees')
                .then(r => r.ok ? r.json() : Promise.reject(new Error('load failed')))
                .then(list => {
                    const items = (Array.isArray(list) ? list : []).filter(w => {
                        const name = String(w && w.name || '').trim();
                        return name && name !== 'main' && (w.managed || w.registered);
                    });
                    existingSelect.innerHTML = items.length === 0
                        ? '<option value="">No managed worktrees yet</option>'
                        : items.map(w => {
                            const name = escapeHtml(String(w.name));
                            const path = escapeHtml(String(w.path || ''));
                            return '<option value="' + name + '" data-path="' + path + '">' + name + '</option>';
                        }).join('');
                })
                .catch(() => {
                    existingSelect.innerHTML = '<option value="">Failed to load worktrees</option>';
                });
        }

        function syncNewTaskWorktreePicker() {
            updateNewTaskWorktreeVisibility();
            if (newTaskModalMode !== 'scheduled') return loadNewTaskWorktreeOptions();
        }

        function renderWorktreeBadgeHtml(t) {
            const wtName = typeof t.worktree_name === 'string' ? t.worktree_name.trim() : '';
            if (!wtName || wtName === 'main') return '';
            const branch = typeof t.branch === 'string' && t.branch.trim() ? t.branch.trim() : '';
            const title = 'Worktree: ' + wtName + (branch ? ' (' + branch + ')' : '');
            return '<span class="worktree-badge" title="' + escapeHtml(title) + '">wt ' + escapeHtml(wtName) + '</span>';
        }

        function updateScheduleCadenceFields() {
            const kind = (document.getElementById('schedule-kind')?.value || 'daily').toLowerCase();
            const intervalGroup = document.getElementById('schedule-interval-group');
            const hoursGroup = document.getElementById('schedule-hours-group');
            const timeGroup = document.getElementById('schedule-time-group');
            const dowGroup = document.getElementById('schedule-dow-group');
            if (intervalGroup) intervalGroup.hidden = kind !== 'interval';
            if (hoursGroup) hoursGroup.hidden = kind !== 'hourly';
            if (timeGroup) timeGroup.hidden = !(kind === 'daily' || kind === 'weekly');
            if (dowGroup) dowGroup.hidden = kind !== 'weekly';
        }

        function openNewTaskModal(initialTab) {
            window.selectedNewTaskRepoIds = [];
            document.getElementById('new-task-modal').classList.add('open');
            switchNewTaskTab(initialTab === 'scheduled' ? 'scheduled' : 'task');
            syncNewTaskRepoPicker();
            syncNewTaskWorktreePicker();
            document.getElementById('task-title').focus();
        }

        function closeNewTaskModal() {
            window.selectedNewTaskRepoIds = [];
            document.getElementById('new-task-modal').classList.remove('open');
            document.getElementById('new-task-form').reset();
            const integrateChk = document.getElementById('task-integrate-main-on-complete');
            if (integrateChk) integrateChk.checked = true;
            switchNewTaskTab('task');
            closeAllDuskySelects(false);
            syncNewTaskRepoPicker();
            syncNewTaskWorktreePicker();
        }

        function showToast(msg, isError) {
            const t = document.getElementById('toast');
            t.textContent = msg;
            t.style.borderColor = isError ? 'var(--swimlane-blocked)' : 'var(--badge-ok)';
            t.style.display = 'block';
            setTimeout(() => { t.style.display = 'none'; }, 3500);
        }

        function showCreatedTaskNotice(task) {
            const filter = document.getElementById('board-priority-filter');
            const priority = boardTaskPriority(task);
            if (!filter.value || filter.value === priority) return;

            const notice = document.getElementById('created-task-notice');
            const button = document.getElementById('reveal-created-task');
            notice.hidden = false;
            document.getElementById('created-task-message').textContent =
                'Task ' + task.code + ' is hidden by the selected priority filter.';

            const reveal = async () => {
                const initialFocus = document.activeElement;
                if (filter.value && filter.value !== priority) {
                    filter.value = '';
                    renderTasks(window.lastLoadedTasks || []);
                }
                const cardId = 'task-card-' + task.code.toUpperCase();
                let card = document.getElementById(cardId);
                if (!card) {
                    await fetchTasks();
                    if (button.onclick !== reveal) return;
                    card = document.getElementById(cardId);
                }
                if (!card) {
                    showToast('Task ' + task.code + ' is not visible on the board yet.', true);
                    return;
                }

                const moveFocus = document.activeElement === initialFocus;
                notice.hidden = true;
                button.onclick = null;
                if (moveFocus) {
                    scrollToTask(task.code);
                    const control = card.querySelector('[data-card-control]:not(:disabled)');
                    control?.focus({ preventScroll: true });
                }
            };
            button.onclick = reveal;
        }

        function handleCreateTask(e) {
            e.preventDefault();
            document.getElementById('created-task-notice').hidden = true;
            document.getElementById('reveal-created-task').onclick = null;
            const title = document.getElementById('task-title').value.trim();
            if (!title) {
                showToast('Task title is required', true);
                return;
            }
            const priority = document.getElementById('task-priority').value;
            const repoGroup = document.getElementById('task-repo-group');
            const repoIds = (repoGroup && !repoGroup.hidden && Array.isArray(window.selectedNewTaskRepoIds))
                ? window.selectedNewTaskRepoIds.filter(Boolean)
                : [];
            if (repoGroup && !repoGroup.hidden && repoIds.length === 0) {
                showToast('Select at least one repository', true);
                return;
            }
            const repo_id = repoIds.length > 0 ? repoIds[0] : null;
            const description = document.getElementById('task-desc').value.trim();

            if (newTaskModalMode === 'scheduled') {
                const kind = (document.getElementById('schedule-kind')?.value || 'daily').toLowerCase();
                let interval_minutes = 60;
                if (kind === 'interval') {
                    interval_minutes = parseInt(document.getElementById('schedule-interval-mins')?.value || '15', 10);
                    if (isNaN(interval_minutes) || interval_minutes < 15) {
                        showToast('Schedule interval must be at least 15 minutes', true);
                        return;
                    }
                } else if (kind === 'hourly') {
                    const hrs = parseInt(document.getElementById('schedule-interval-hours')?.value || '1', 10);
                    if (isNaN(hrs) || hrs < 1) {
                        showToast('Hourly interval must be at least 1 hour', true);
                        return;
                    }
                    interval_minutes = hrs * 60;
                } else if (kind === 'daily') {
                    interval_minutes = 1440;
                } else if (kind === 'weekly') {
                    interval_minutes = 10080;
                }
                const time_of_day = (document.getElementById('schedule-time-of-day')?.value || '09:00').trim();
                const day_of_week = parseInt(document.getElementById('schedule-day-of-week')?.value || '1', 10) || 1;
                const utc_offset_minutes = -new Date().getTimezoneOffset();
                const auto_start = !!document.getElementById('schedule-auto-start')?.checked;
                const skip_if_active = !!document.getElementById('schedule-skip-if-active')?.checked;

                duskyFetch('/api/schedules', {
                    method: 'POST',
                    headers: { 'Content-Type': 'application/json' },
                    body: JSON.stringify({
                        title: title,
                        priority: priority,
                        description: description || null,
                        repo_ids: repoIds.length > 0 ? repoIds : null,
                        schedule: {
                            kind: kind,
                            interval_minutes: interval_minutes,
                            time_of_day: time_of_day,
                            day_of_week: day_of_week,
                            utc_offset_minutes: utc_offset_minutes
                        },
                        enabled: true,
                        auto_start: auto_start,
                        skip_if_active: skip_if_active
                    })
                })
                .then(r => {
                    if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                    return r.json();
                })
                .then(sched => {
                    closeNewTaskModal();
                    showToast('Created schedule "' + sched.title + '" (saved to scheduled.json)', false);
                    fetchSchedulesBadge();
                })
                .catch(err => {
                    showToast('Failed to create schedule: ' + err.message, true);
                });
                return;
            }

            const blockedByRaw = document.getElementById('task-blocked-by').value.trim();
            const blocked_by = blockedByRaw ? blockedByRaw.split(',').map(s => s.trim()).filter(Boolean) : null;

            const worktree_mode = (document.getElementById('task-worktree-mode')?.value || 'main').toLowerCase();
            let worktree_name = null;
            let worktree_path = null;
            let rebase_on_complete = null;
            let merge_on_complete = null;
            let effective_repo_id = repo_id;
            if (worktree_mode !== 'main') {
                const integrateMain = !!document.getElementById('task-integrate-main-on-complete')?.checked;
                merge_on_complete = integrateMain;
                rebase_on_complete = integrateMain;
                if (!effective_repo_id) {
                    const fallbackRepo = resolveNewTaskPrimaryRepoId();
                    effective_repo_id = fallbackRepo || null;
                }
                if (!effective_repo_id) {
                    showToast('Select a repository for worktree tasks', true);
                    return;
                }
                if (worktree_mode === 'new') {
                    let rawName = (document.getElementById('task-worktree-new-name')?.value || '').trim();
                    if (!rawName) rawName = slugifyForWorktree(title);
                    worktree_name = rawName;
                } else if (worktree_mode === 'existing') {
                    const sel = document.getElementById('task-worktree-existing');
                    const opt = sel && sel.selectedOptions && sel.selectedOptions[0];
                    worktree_name = opt && opt.value ? opt.value : null;
                    worktree_path = opt ? opt.getAttribute('data-path') : null;
                    if (!worktree_name) {
                        showToast('Select an existing worktree', true);
                        return;
                    }
                }
            }

            const taskModeEl = document.getElementById('task-mode');
            const modeRaw = (taskModeEl && taskModeEl.value) ? taskModeEl.value : 'auto';
            const mode = modeRaw === 'auto' ? null : modeRaw;

            const payload = {
                title: title,
                priority: priority,
                repo_id: effective_repo_id,
                repo_ids: repoIds.length > 0 ? repoIds : null,
                description: description || null,
                blocked_by: blocked_by,
                mode: mode
            };
            if (worktree_mode !== 'main') {
                payload.worktree_mode = worktree_mode;
                payload.worktree_name = worktree_name;
                if (worktree_path) payload.worktree_path = worktree_path;
                payload.rebase_on_complete = rebase_on_complete;
                payload.merge_on_complete = merge_on_complete;
            }

            duskyFetch('/api/tasks', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify(payload)
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                return r.json();
            })
            .then(task => {
                closeNewTaskModal();
                showToast('Created task ' + task.code + ' (' + task.slug + ')', false);
                showCreatedTaskNotice(task);
                refreshBoard();
            })
            .catch(err => {
                showToast('Failed to create task: ' + err.message, true);
            });
        }

        let pendingDepQueueTaskCode = null;
        let pendingDepQueueRepoId = null;

        function computeUnstartedDepChain(targetCode, repoId) {
            const allTasks = Array.isArray(window.lastLoadedTasks) ? window.lastLoadedTasks : [];
            const rid = (typeof repoId === 'string' && repoId.trim()) ? repoId.trim() : '';
            const tasks = rid ? allTasks.filter(t => String(t && t.repo_id || '').trim() === rid) : allTasks;
            const byCode = new Map();
            tasks.forEach(t => {
                const c = String(t && t.code || '').trim().toUpperCase();
                if (c) byCode.set(c, t);
            });
            const normTarget = String(targetCode || '').trim().toUpperCase();
            const visiting = new Set();
            const visited = new Set();
            const chain = [];
            let hasInflight = false;
            let blockedErr = null;

            function dfs(code) {
                if (blockedErr) return;
                if (visiting.has(code)) {
                    blockedErr = 'Dependency cycle detected involving ' + code;
                    return;
                }
                if (visited.has(code)) return;
                visiting.add(code);
                const t = byCode.get(code);
                const deps = t ? getTaskUnresolvedDeps(t, tasks) : [];
                for (const rawDep of deps) {
                    const dep = String(rawDep || '').trim().toUpperCase();
                    if (!dep) continue;
                    const depTask = byCode.get(dep);
                    if (depTask) {
                        const depRaw = String(depTask.status || '').toUpperCase().trim();
                        const depFailed = ['BLOCKED', 'FAILED', 'TIMED_OUT', 'VERIFY_FAIL', 'QUALITY_GATE_FAIL'].includes(depRaw);
                        const depAttn = depTask.userInput === 'REQUIRED';
                        if (depFailed || depAttn) {
                            blockedErr = 'Prerequisite ' + dep + ' is currently in Blocked (' + (depAttn ? 'ATTN' : depRaw) + ') — resolve it first.';
                            return;
                        }
                    }
                    dfs(dep);
                    if (blockedErr) return;
                    const isDepRunning = Boolean(depTask && !depTask.paused && depTask.pid);
                    const isDepQueued = Boolean(depTask && depTask.queued);
                    if (isDepRunning || isDepQueued) {
                        hasInflight = true;
                    } else if (depTask && !chain.includes(dep)) {
                        chain.push(dep);
                    }
                }
                visiting.delete(code);
                visited.add(code);
            }

            dfs(normTarget);
            return { chain, hasInflight, error: blockedErr };
        }

        function openDepQueueModal(code, chain, repoId) {
            pendingDepQueueTaskCode = code;
            pendingDepQueueRepoId = (typeof repoId === 'string' && repoId.trim()) ? repoId.trim() : null;
            const summaryEl = document.getElementById('dep-queue-summary');
            const listEl = document.getElementById('dep-queue-list');
            const cb = document.getElementById('dep-queue-always-checkbox');
            const onlyBtn = document.getElementById('dep-queue-task-only-btn');
            const btn = document.getElementById('dep-queue-confirm-btn');
            if (summaryEl) {
                summaryEl.textContent = 'Task ' + code + ' depends on ' + chain.length + ' idle prerequisite(s) (' + chain.join(', ') + '). Queue the full chain in dependency order, or queue ' + code + ' only (it will wait until prerequisites complete)?';
            }
            if (listEl) {
                const fullChain = chain.concat([code]);
                listEl.innerHTML = fullChain.map((c, idx) =>
                    '<span class="dep-pill" style="cursor:default;">' + escapeHtml(c) + '</span>' +
                    (idx < fullChain.length - 1 ? '<span style="color:var(--text-dim);">→</span>' : '')
                ).join('');
            }
            if (cb) cb.checked = false;
            if (onlyBtn) onlyBtn.textContent = 'Queue ' + code + ' Only';
            if (btn) btn.textContent = 'Queue All (' + (chain.length + 1) + ')';
            document.getElementById('dep-queue-modal')?.classList?.add('open');
        }

        function closeDepQueueModal() {
            pendingDepQueueTaskCode = null;
            pendingDepQueueRepoId = null;
            document.getElementById('dep-queue-modal')?.classList?.remove('open');
        }

        function confirmDepQueueTaskOnly() {
            const code = pendingDepQueueTaskCode;
            const repoId = pendingDepQueueRepoId;
            closeDepQueueModal();
            if (!code) return;
            executeStartTask(code, { queueOnly: true }, repoId);
        }

        function confirmDepQueueStart() {
            const code = pendingDepQueueTaskCode;
            const repoId = pendingDepQueueRepoId;
            const alwaysAuto = Boolean(document.getElementById('dep-queue-always-checkbox')?.checked);
            closeDepQueueModal();
            if (!code) return;
            const proceed = () => executeStartTask(code, { queueDependencies: true }, repoId);
            if (alwaysAuto) {
                window.autoQueueDependencies = true;
                duskyFetch('/api/settings', {
                    method: 'POST',
                    headers: { 'Content-Type': 'application/json' },
                    body: JSON.stringify({ auto_queue_dependencies: true })
                }).finally(proceed);
            } else {
                proceed();
            }
        }

        function executeStartTask(code, optionsOrQueueDeps, repoId) {
            if (typeof repoId === 'string' && repoId.trim()) {
                window.activeTaskRepoId = repoId.trim();
            }
            const queueDependencies = typeof optionsOrQueueDeps === 'object' && optionsOrQueueDeps !== null
                ? Boolean(optionsOrQueueDeps.queueDependencies)
                : Boolean(optionsOrQueueDeps);
            const queueOnly = typeof optionsOrQueueDeps === 'object' && optionsOrQueueDeps !== null
                ? Boolean(optionsOrQueueDeps.queueOnly)
                : false;
            let init = { method: 'POST' };
            if (queueDependencies || queueOnly) {
                const payload = {};
                if (queueDependencies) payload.queue_dependencies = true;
                if (queueOnly) payload.queue_only = true;
                init = {
                    method: 'POST',
                    headers: { 'Content-Type': 'application/json' },
                    body: JSON.stringify(payload),
                };
            }
            duskyFetch(taskApiUrl(code, '/start', repoId), init)
                .then(r => {
                    if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                    return r.json();
                })
                .then(res => {
                    showToast(res.message || (res.status === 'queued' ? 'Queued ' + code : 'Started work on ' + code), false);
                    refreshBoard();
                })
                .catch(err => {
                    showToast('Error starting task ' + code + ': ' + err.message, true);
                });
        }

        function startTask(code, repoId) {
            const effectiveRepoId = (typeof repoId === 'string' && repoId.trim())
                ? repoId.trim()
                : (window.activeTaskRepoId || null);
            if (effectiveRepoId) {
                window.activeTaskRepoId = effectiveRepoId;
            }
            const { chain, hasInflight, error } = computeUnstartedDepChain(code, effectiveRepoId);
            if (error) {
                showToast(error, true);
                return;
            }
            if (chain.length > 0 && !window.autoQueueDependencies) {
                openDepQueueModal(code, chain, effectiveRepoId);
                return;
            }
            if (chain.length > 0) {
                executeStartTask(code, { queueDependencies: true }, effectiveRepoId);
                return;
            }
            if (hasInflight) {
                executeStartTask(code, { queueOnly: true }, effectiveRepoId);
                return;
            }
            executeStartTask(code, false, effectiveRepoId);
        }

        function retryTask(code, phase, repoId) {
            const targetPhase = phase || 'verify';
            duskyFetch(taskApiUrl(code, '/rerun', repoId), {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({
                    phase: targetPhase,
                    reason: 'Retry failed gate (' + targetPhase + ')',
                    operator: 'operator'
                })
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                return r.json();
            })
            .then(res => {
                showToast('Reset ' + code + ' (' + targetPhase + ') for retry. Starting execution...', false);
                startTask(code, repoId);
            })
            .catch(err => {
                showToast('Failed to prepare retry: ' + err.message, true);
            });
        }

        function taskFromBoard(code) {
            if (!code || !Array.isArray(window.lastLoadedTasks)) return null;
            const want = String(code).toUpperCase().trim();
            return window.lastLoadedTasks.find(t => String(t.code || '').toUpperCase().trim() === want) || null;
        }

        function taskNeedsCommentaryRetryDefault(task) {
            if (!task) return false;
            if (!task.paused && task.pid) return false;
            if (task.userInput === 'REQUIRED') return true;
            const rawStatus = String(task.status || '').toUpperCase().trim();
            return ['FAILED', 'TIMED_OUT', 'VERIFY_FAIL', 'QUALITY_GATE_FAIL', 'BLOCKED'].includes(rawStatus);
        }

        function inferCommentaryRetryPhase(task) {
            const rawStatus = String((task && task.status) || '').toUpperCase().trim();
            if (rawStatus === 'QUALITY_GATE_FAIL') return 'review';
            if (rawStatus === 'VERIFY_FAIL') return 'verify';
            return 'verify';
        }

        function taskNeedsGateRerunBeforeRetry(task) {
            const rawStatus = String((task && task.status) || '').toUpperCase().trim();
            return ['FAILED', 'TIMED_OUT', 'VERIFY_FAIL', 'QUALITY_GATE_FAIL'].includes(rawStatus);
        }

        function syncCommentaryModalActions(task) {
            const primary = document.getElementById('commentary-btn-primary');
            const addOnly = document.getElementById('commentary-btn-add-only');
            const blocked = taskNeedsCommentaryRetryDefault(task);
            const retryPhaseEl = document.getElementById('commentary-retry-phase');
            if (retryPhaseEl && task) {
                retryPhaseEl.value = inferCommentaryRetryPhase(task);
            }
            if (!primary || !addOnly) return;
            if (blocked) {
                primary.textContent = 'Add & Retry';
                primary.dataset.commentaryAction = 'add-retry';
                addOnly.hidden = false;
            } else {
                primary.textContent = 'Submit Guidance';
                primary.dataset.commentaryAction = 'add';
                addOnly.hidden = true;
            }
        }

        function openCommentaryModal(code, repoId) {
            document.getElementById('commentary-task-id').value = code;
            document.getElementById('commentary-task-code').textContent = code;
            const rid = (typeof repoId === 'string' && repoId.trim()) ? repoId.trim() : '';
            const repoInput = document.getElementById('commentary-repo-id');
            if (repoInput) repoInput.value = rid;
            const task = taskFromBoard(code);
            if (rid) window.activeTaskRepoId = rid;
            syncCommentaryModalActions(task);
            document.getElementById('commentary-modal').classList.add('open');
            document.getElementById('commentary-text').focus();
        }

        function closeCommentaryModal() {
            document.getElementById('commentary-modal').classList.remove('open');
            document.getElementById('commentary-form').reset();
            syncCommentaryModalActions(null);
        }

        function postTaskCommentary(code, phase, text, repoId) {
            return duskyFetch(taskApiUrl(code, '/commentary', repoId), {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({
                    commentary: text,
                    target_phase: phase === 'any' ? null : phase,
                    author: 'operator'
                })
            }).then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                return r.json();
            });
        }

        function handleCommentaryAddOnly(e) {
            if (e && typeof e.preventDefault === 'function') e.preventDefault();
            handleCreateCommentary(e, 'add');
        }

        function handleCreateCommentary(e, forcedAction) {
            if (e && typeof e.preventDefault === 'function') e.preventDefault();
            const code = document.getElementById('commentary-task-id').value;
            const phase = document.getElementById('commentary-phase').value;
            const text = document.getElementById('commentary-text').value.trim();
            const repoInput = document.getElementById('commentary-repo-id');
            const repoId = repoInput && repoInput.value ? repoInput.value : null;
            const primary = document.getElementById('commentary-btn-primary');
            const action = forcedAction || (primary && primary.dataset.commentaryAction) || 'add';
            const task = taskFromBoard(code);
            const retryPhase = document.getElementById('commentary-retry-phase')?.value || inferCommentaryRetryPhase(task);

            postTaskCommentary(code, phase, text, repoId)
            .then(() => {
                if (action !== 'add-retry') {
                    closeCommentaryModal();
                    showToast('Steering guidance recorded for ' + code, false);
                    return;
                }
                const chain = () => {
                    closeCommentaryModal();
                    showToast('Guidance recorded; retrying ' + code + '...', false);
                    startTask(code, repoId);
                };
                if (taskNeedsGateRerunBeforeRetry(task)) {
                    return duskyFetch(taskApiUrl(code, '/rerun', repoId), {
                        method: 'POST',
                        headers: { 'Content-Type': 'application/json' },
                        body: JSON.stringify({
                            phase: retryPhase,
                            reason: 'Add & Retry after steering commentary',
                            operator: 'operator'
                        })
                    }).then(r => {
                        if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                        return r.json();
                    }).then(chain);
                }
                chain();
            })
            .catch(err => {
                showToast('Failed to record guidance: ' + err.message, true);
            });
        }

        function pauseTask(code, mode, repoId) {
            if (typeof repoId === 'string' && repoId.trim()) window.activeTaskRepoId = repoId.trim();
            duskyFetch(taskApiUrl(code, '/pause', repoId), {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ mode: mode || 'graceful' })
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                return r.json();
            })
            .then(res => {
                showToast('Pause requested (' + (res.mode || mode) + ') for ' + code, false);
                refreshBoard();
            })
            .catch(err => {
                showToast('Failed to pause ' + code + ': ' + err.message, true);
            });
        }

        function resumeTask(code, repoId) {
            if (typeof repoId === 'string' && repoId.trim()) window.activeTaskRepoId = repoId.trim();
            duskyFetch(taskApiUrl(code, '/resume', repoId), {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' }
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                return r.json();
            })
            .then(() => {
                showToast('Resumed task ' + code, false);
                refreshBoard();
            })
            .catch(err => {
                showToast('Failed to resume ' + code + ': ' + err.message, true);
            });
        }

        let currentInspectorTask = null;
        let currentInspectorRepoId = null;
        window.activeTaskRepoId = null;

        function taskApiUrl(code, suffix, explicitRepoId) {
            const base = '/api/tasks/' + encodeURIComponent(code) + suffix;
            let rid = (typeof explicitRepoId === 'string' && explicitRepoId.trim()) ? explicitRepoId.trim() : '';
            if (!rid && currentInspectorTask === code && currentInspectorRepoId) {
                rid = currentInspectorRepoId;
            }
            if (!rid && window.activeTaskRepoId) {
                rid = window.activeTaskRepoId;
            }
            if (!rid && Array.isArray(window.lastLoadedTasks)) {
                const match = window.lastLoadedTasks.find(t => String(t.code || '').toUpperCase() === String(code || '').toUpperCase() && t.repo_id);
                if (match && match.repo_id) rid = String(match.repo_id);
            }
            return rid ? (base + '?repo=' + encodeURIComponent(rid)) : base;
        }
        let currentInspectorLogs = [];
        let currentInspectorAnalytics = null;
        let currentInspectorArtifacts = [];
        let currentInspectorChatHistory = [];
        let liveInspectorPhaseUpdates = {};
        let currentInspectorRawOutput = '';
        let currentInspectorPhaseIndex = 0;
        let inspectorSessionId = 0;
        let inspectorRefreshSeq = 0;
        let liveEventSource = null;

        function isCurrentInspectorSession(sessionId, code) {
            return sessionId === inspectorSessionId && currentInspectorTask === code;
        }

        function isCurrentInspectorRefresh(sessionId, refreshSeq, code) {
            return isCurrentInspectorSession(sessionId, code) && refreshSeq === inspectorRefreshSeq;
        }

        function formatAuditTimestamp(ts) {
            if (!ts || typeof ts !== 'string') return '-';
            const trimmed = ts.trim();
            if (!trimmed) return '-';
            return trimmed.replace('T', ' ').replace(/Z$/, ' UTC');
        }

        function renderInspectorErrorBanner(taskObj) {
            const errEl = document.getElementById('inspector-error-banner');
            if (!errEl) return;
            const rawStatus = String((taskObj && taskObj.status) || '').toUpperCase();
            const isErrorState = rawStatus === 'FAILED' || rawStatus === 'TIMED_OUT' || rawStatus === 'VERIFY_FAIL' || rawStatus === 'QUALITY_GATE_FAIL';
            if (!isErrorState) {
                errEl.hidden = true;
                errEl.innerHTML = '';
                return;
            }
            const desc = rawStatus === 'VERIFY_FAIL'
                ? 'Verification gate failed. Inspect verify-results.md or retry the verify stage.'
                : rawStatus === 'QUALITY_GATE_FAIL'
                    ? 'Code review gate failed. Inspect review-report.md or request rework.'
                    : rawStatus === 'TIMED_OUT'
                        ? 'Task execution timed out before completion.'
                        : 'Task execution failed. Review the phase transcript below for details.';
            errEl.hidden = false;
            errEl.innerHTML = '<div class="inspector-error-banner-title"><span class="callout-pill callout-pill-error">ERROR</span><span>' + escapeHtml(rawStatus.replace(/_/g, ' ')) + '</span></div>'
                + '<div class="inspector-question-banner-body">' + escapeHtml(desc) + '</div>';
        }

        function renderInspectorQuestionBanner(code) {
            const bannerEl = document.getElementById('inspector-question-banner');
            if (!bannerEl) return;
            if (!code) {
                renderInspectorErrorBanner(null);
                bannerEl.hidden = true;
                bannerEl.innerHTML = '';
                return;
            }
            const pendingRow = (Array.isArray(currentInspectorChatHistory) ? currentInspectorChatHistory : [])
                .find(e => e && e.kind === 'question' && e.status === 'pending');
            const taskObj = (Array.isArray(window.lastLoadedTasks) ? window.lastLoadedTasks : [])
                .find(t => String(t.code ?? '') === String(code));
            renderInspectorErrorBanner(taskObj);
            const isWaiting = Boolean(pendingRow) || (taskObj && taskObj.userInput === 'REQUIRED');
            if (!isWaiting) {
                bannerEl.hidden = true;
                bannerEl.innerHTML = '';
                return;
            }
            const questionText = (pendingRow && pendingRow.message)
                || (taskObj && taskObj.pending_question)
                || 'Agent is awaiting your decision or guidance to resume execution.';
            const safeCode = safeTaskCode(code);
            const answerBtn = safeCode
                ? '<button type="button" class="btn-card-action" style="background:#f59e0b; color:#0f172a; font-weight:700; padding:0.4rem 0.85rem;" onclick="promptTaskAnswer(\'' + escapeHtml(safeCode) + '\')">💬 Answer &amp; Resume</button>'
                : '';
            bannerEl.hidden = false;
            bannerEl.innerHTML = `
                <div class="inspector-question-banner-title" style="display:flex; align-items:center; gap:0.5rem;"><span class="callout-pill callout-pill-attn">ATTN</span><span>Agent Question Awaiting Your Answer</span></div>
                <div class="inspector-question-banner-body">${escapeHtml(questionText)}</div>
                <div class="inspector-question-banner-actions">
                    ${answerBtn}
                    <span style="font-size:0.75rem; color:var(--text-dim);">Tip: You can promote your answer to <strong>What Would Self Do? (WWSD)</strong> in <code>~/.dusky/wwsd</code>.</span>
                </div>
            `;
        }

        function renderInspectorChatHistoryTable() {
            const container = document.getElementById('inspector-chat-history-container');
            if (!container) return;
            const entries = Array.isArray(currentInspectorChatHistory) ? currentInspectorChatHistory : [];
            const safeCode = safeTaskCode(currentInspectorTask);
            let bodyHtml = '';
            if (entries.length === 0) {
                bodyHtml = '<div style="padding:0.75rem 0.85rem; font-size:0.78rem; color:var(--text-dim);">No clarification questions or steering commentary recorded yet.</div>';
            } else {
                const rowsHtml = entries.map((entry, idx) => {
                    const kind = String(entry.kind || 'commentary');
                    const phase = String(entry.phase || 'any');
                    const author = String(entry.author || '-');
                    const status = String(entry.status || '');
                    const kindBadge = kind === 'question'
                        ? '<span class="priority-badge" style="background:rgba(245,158,11,0.25); color:#f59e0b; border:1px solid #f59e0b;">Question</span>'
                        : kind === 'qa'
                            ? '<span class="priority-badge" style="background:rgba(14,165,233,0.18); color:#38bdf8; border:1px solid rgba(56,189,248,0.45);">Clarification</span>'
                            : '<span class="priority-badge" style="background:var(--bg-elevated); color:var(--text-dim); border:1px solid var(--border);">Steering</span>';
                    let messageHtml = '';
                    if (entry.question && kind !== 'question') {
                        messageHtml = '<div class="chat-audit-question-line">Q: ' + escapeHtml(entry.question) + '</div>'
                            + '<div class="chat-audit-msg">A: ' + escapeHtml(entry.message || '') + '</div>';
                    } else {
                        messageHtml = '<div class="chat-audit-msg">' + escapeHtml(entry.message || '') + '</div>';
                    }
                    const entryKey = String(entry.id || ('row-' + idx));
                    const isPromoting = promotingWwsdKeys.has(entryKey);
                    let wwsdCell = '';
                    if (kind === 'question' && status === 'pending') {
                        wwsdCell = safeCode
                            ? '<button type="button" class="btn-card-action" style="background:#f59e0b; color:#0f172a; font-weight:600;" data-inspector-action="answer" data-task-code="' + escapeHtml(safeCode) + '">💬 Answer</button>'
                            : '<span style="color:var(--text-dim);">Pending</span>';
                    } else if (entry.promoted_to_wwsd) {
                        wwsdCell = '<span class="wwsd-badge-promoted" title="Saved in ~/.dusky/wwsd (What Would Self Do?)">✓ In WWSD</span>';
                    } else if (entry.message && String(entry.message).trim()) {
                        const disAttr = isPromoting ? ' disabled' : '';
                        const btnLabel = isPromoting ? 'Promoting...' : '★ Promote to WWSD';
                        wwsdCell = '<button type="button" class="btn-card-action btn-wwsd-promote" data-inspector-action="promote-wwsd" data-wwsd-promote-idx="' + idx + '" data-wwsd-entry-id="' + escapeHtml(entryKey) + '"' + disAttr + ' title="Save to ~/.dusky/wwsd (What Would Self Do?)">' + btnLabel + '</button>';
                    } else {
                        wwsdCell = '-';
                    }
                    return '<tr>'
                        + '<td style="white-space:nowrap; color:var(--text-dim);">' + escapeHtml(formatAuditTimestamp(entry.timestamp)) + '</td>'
                        + '<td>' + kindBadge + '<div style="font-size:0.7rem; color:var(--text-dim); margin-top:0.2rem;">' + escapeHtml(phase) + '</div></td>'
                        + '<td style="white-space:nowrap;">' + escapeHtml(author) + '</td>'
                        + '<td>' + messageHtml + '</td>'
                        + '<td style="white-space:nowrap;">' + wwsdCell + '</td>'
                        + '</tr>';
                }).join('');
                bodyHtml = '<table class="chat-audit-table">'
                    + '<thead><tr>'
                    + '<th>Time</th>'
                    + '<th>Type / Phase</th>'
                    + '<th>Author</th>'
                    + '<th>Message / Decision</th>'
                    + '<th title="What Would Self Do? (~/.dusky/wwsd)">WWSD</th>'
                    + '</tr></thead>'
                    + '<tbody>' + rowsHtml + '</tbody>'
                    + '</table>';
            }
            container.innerHTML = '<div class="chat-audit-section">'
                + '<div class="chat-audit-header">'
                + '<span>Chat &amp; Clarification Audit History</span>'
                + '<span style="font-size:0.72rem; font-weight:400; color:var(--text-dim);">Promote standing decisions to <strong>What Would Self Do? (WWSD)</strong></span>'
                + '</div>'
                + bodyHtml
                + '</div>';
        }

        const promotingWwsdKeys = new Set();
        let wwsdPreviewOmitTaskCode = true;

        function closeWwsdPreviewModal() {
            document.getElementById('wwsd-preview-modal')?.classList.remove('open');
        }

        function openWwsdPreviewModal({ taskCode, question, decision, entryKey, generalizableDefault }) {
            if (!decision || !String(decision).trim()) return;
            const codeEl = document.getElementById('wwsd-preview-task-code');
            const keyEl = document.getElementById('wwsd-preview-entry-key');
            if (codeEl) codeEl.value = taskCode || '';
            if (keyEl) keyEl.value = entryKey || '';
            const qEl = document.getElementById('wwsd-preview-question');
            if (qEl) qEl.value = question ? String(question) : '';
            const principleEl = document.getElementById('wwsd-preview-principle');
            const cautionEl = document.getElementById('wwsd-preview-caution');
            if (principleEl) principleEl.value = 'Synthesising…';
            if (cautionEl) { cautionEl.hidden = true; cautionEl.textContent = ''; }
            const scopeGlobal = document.getElementById('wwsd-preview-scope-global');
            const scopeRepo = document.getElementById('wwsd-preview-scope-repo');
            wwsdPreviewOmitTaskCode = true;
            document.getElementById('wwsd-preview-modal')?.classList.add('open');

            duskyFetch('/api/wwsd/synthesize', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({
                    task_code: taskCode || undefined,
                    question: question || undefined,
                    decision: String(decision).trim(),
                }),
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Synthesis failed'); });
                return r.json();
            })
            .then(syn => {
                if (!principleEl) return;
                principleEl.value = (syn && syn.principle) ? syn.principle : String(decision).trim();
                const gen = Boolean(syn && syn.generalizable);
                wwsdPreviewOmitTaskCode = gen;
                if (scopeGlobal && scopeRepo) {
                    scopeGlobal.checked = gen;
                    scopeRepo.checked = !gen;
                }
                if (cautionEl && syn && syn.caution) {
                    cautionEl.textContent = syn.caution;
                    cautionEl.hidden = false;
                }
            })
            .catch(err => {
                if (principleEl) principleEl.value = String(decision).trim();
                wwsdPreviewOmitTaskCode = typeof generalizableDefault === 'boolean' ? generalizableDefault : false;
                showToast('WWSD synthesis fallback: ' + err.message, true);
            });
        }

        function confirmWwsdPreview() {
            const taskCode = document.getElementById('wwsd-preview-task-code')?.value || '';
            const entryKey = document.getElementById('wwsd-preview-entry-key')?.value || '';
            const question = document.getElementById('wwsd-preview-question')?.value || '';
            const principle = document.getElementById('wwsd-preview-principle')?.value?.trim() || '';
            if (!principle) {
                showToast('Principle text is required', true);
                return;
            }
            const scopeRepo = document.getElementById('wwsd-preview-scope-repo')?.checked;
            const scope = scopeRepo ? 'repo' : 'global';
            const omitTaskCode = wwsdPreviewOmitTaskCode || !taskCode;
            if (entryKey) promotingWwsdKeys.add(entryKey);
            renderInspectorChatHistoryTable();
            const sessionId = inspectorSessionId;
            const inspectorCode = currentInspectorTask;

            duskyFetch('/api/wwsd/promote', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({
                    task_code: omitTaskCode ? undefined : taskCode,
                    question: question || undefined,
                    decision: principle,
                    scope: scope,
                    omit_task_code: omitTaskCode,
                }),
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Failed to promote to WWSD'); });
                return r.json();
            })
            .then(res => {
                closeWwsdPreviewModal();
                if (entryKey) promotingWwsdKeys.delete(entryKey);
                if (entryKey && (typeof isCurrentInspectorSession === 'function' ? isCurrentInspectorSession(sessionId, inspectorCode) : (currentInspectorTask === inspectorCode))) {
                    const liveEntries = Array.isArray(currentInspectorChatHistory) ? currentInspectorChatHistory : [];
                    const liveEntry = liveEntries.find((e, idx) => String(e.id || ('row-' + idx)) === entryKey);
                    if (liveEntry) liveEntry.promoted_to_wwsd = true;
                    renderInspectorChatHistoryTable();
                }
                const where = res && res.path ? res.path : (scope === 'repo' ? 'repo wwsd' : '~/.dusky/wwsd');
                const msg = res && res.already_present
                    ? 'Already recorded in WWSD'
                    : 'Saved reusable principle to ' + where;
                showToast(msg, false);
                if (inspectorCode) refreshInspector();
            })
            .catch(err => {
                if (entryKey) promotingWwsdKeys.delete(entryKey);
                renderInspectorChatHistoryTable();
                showToast('Failed to promote to WWSD: ' + err.message, true);
            });
        }

        function promoteAuditEntryToWwsd(idx) {
            const entries = Array.isArray(currentInspectorChatHistory) ? currentInspectorChatHistory : [];
            let entry = null;
            let entryKey = '';
            if (typeof idx === 'number') {
                entry = entries[idx] || null;
                entryKey = entry ? String(entry.id || ('row-' + idx)) : '';
            } else {
                entryKey = String(idx || '');
                entry = entries.find((e, i) => String(e.id || ('row-' + i)) === entryKey) || null;
            }
            if (!entry || !entry.message || !String(entry.message).trim()) return;
            if (!entryKey || promotingWwsdKeys.has(entryKey)) return;
            openWwsdPreviewModal({
                taskCode: currentInspectorTask || undefined,
                question: entry.question || undefined,
                decision: String(entry.message).trim(),
                entryKey: entryKey,
            });
        }

        let currentInspectorSelectedRunId = null;

        function isPlaceholderAgentProvider(provider) {
            const p = String(provider || '').trim().toLowerCase();
            return !p || p === 'flow' || p === 'orchestrator';
        }

        function formatInspectorAgentLabel(provider, model) {
            if (isPlaceholderAgentProvider(provider)) return '';
            const p = String(provider).trim();
            const m = String(model || '').trim();
            if (m && m.toLowerCase() !== p.toLowerCase() && !m.includes('(')) {
                return p + ' (' + m + ')';
            }
            return p;
        }

        function resetInspectorViewState(code) {
            currentInspectorLogs = [];
            currentInspectorAnalytics = null;
            currentInspectorArtifacts = [];
            currentInspectorChatHistory = [];
            liveInspectorPhaseUpdates = {};
            currentInspectorRawOutput = '';
            currentInspectorPhaseIndex = 0;
            currentInspectorSelectedRunId = null;

            const agentsPill = document.getElementById('inspector-agents-pill');
            if (agentsPill) {
                agentsPill.hidden = true;
                agentsPill.textContent = 'Agent: -';
            }
            const agentHistoryEl = document.getElementById('inspector-agent-history-panel');
            if (agentHistoryEl) {
                agentHistoryEl.hidden = true;
                agentHistoryEl.innerHTML = '';
            }

            const runsEl = document.getElementById('kpi-runs');
            if (runsEl) runsEl.textContent = '0';
            const durEl = document.getElementById('kpi-duration');
            if (durEl) durEl.textContent = '0s';
            const phasesEl = document.getElementById('kpi-phases');
            if (phasesEl) phasesEl.textContent = '0';
            const statusEl = document.getElementById('kpi-status');
            if (statusEl) statusEl.textContent = '-';

            const stepsEl = document.getElementById('inspector-steps-table-container');
            if (stepsEl) stepsEl.innerHTML = '';
            const tabsEl = document.getElementById('inspector-phase-tabs');
            if (tabsEl) tabsEl.innerHTML = '';
            const chatEl = document.getElementById('inspector-chat-history-container');
            if (chatEl) chatEl.innerHTML = '';
            const toggleBtn = document.getElementById('btn-toggle-all-artifacts');
            if (toggleBtn) toggleBtn.style.display = 'none';

            const taskCodeEl = document.getElementById('inspector-task-code');
            const contentEl = document.getElementById('inspector-phase-content');
            const artifactsEl = document.getElementById('inspector-artifacts');
            updateInspectorStartDate(code);
            renderInspectorQuestionBanner(code);
            if (code) {
                if (taskCodeEl) taskCodeEl.textContent = code;
                if (contentEl) {
                    contentEl.innerHTML = '<div class="empty-placeholder">Loading execution logs for ' + escapeHtml(code) + '…</div>';
                }
                if (artifactsEl) artifactsEl.textContent = 'Loading task files…';
            } else {
                if (contentEl) contentEl.innerHTML = '';
                if (artifactsEl) artifactsEl.textContent = '';
            }
        }

        function isTaskCodeInProgress(code) {
            if (!code) return false;
            const norm = String(code).trim().toUpperCase();
            const allTasks = Array.isArray(window.lastLoadedTasks) ? window.lastLoadedTasks : [];
            const t = allTasks.find(item => String(item.code || '').trim().toUpperCase() === norm);
            if (!t) return false;
            const isRunning = !t.paused && Boolean(t.pid);
            const lane = getTaskLane(t, allTasks);
            return isRunning || lane === 'IN_PROGRESS';
        }

        function resolveInspectorTaskObject(code) {
            if (!code) return null;
            const norm = String(code).trim().toUpperCase();
            if (window.inspectorViewDeleted && window.inspectorDeletedTaskMeta
                && String(window.inspectorDeletedTaskMeta.code || '').trim().toUpperCase() === norm) {
                return window.inspectorDeletedTaskMeta;
            }
            const allTasks = Array.isArray(window.lastLoadedTasks) ? window.lastLoadedTasks : [];
            return allTasks.find(t => String(t.code || '').trim().toUpperCase() === norm) || null;
        }

        function setInspectorDeletedChrome() {
            const deleted = Boolean(window.inspectorViewDeleted);
            const deletedLabel = document.getElementById('inspector-deleted-label');
            const deleteBtn = document.getElementById('inspector-delete-btn');
            const restoreBtn = document.getElementById('inspector-restore-btn');
            if (deletedLabel) deletedLabel.style.display = deleted ? 'inline' : 'none';
            if (deleteBtn) deleteBtn.style.display = deleted ? 'none' : '';
            if (restoreBtn) restoreBtn.style.display = deleted ? '' : 'none';
        }

        function updateInspectorStartDate(code) {
            const createdEl = document.getElementById('inspector-created-at');
            const startedEl = document.getElementById('inspector-started-at');
            const backlogEl = document.getElementById('inspector-backlog-time');
            const blockedEl = document.getElementById('inspector-blocked-time');
            if (!startedEl) return;
            if (!code) {
                if (createdEl) createdEl.textContent = 'Created: -';
                startedEl.textContent = 'Not started';
                startedEl.title = 'Start button has not been pressed yet';
                if (backlogEl) backlogEl.textContent = 'Backlog: -';
                if (blockedEl) blockedEl.style.display = 'none';
                const wtPanelEmpty = document.getElementById('inspector-worktree-panel');
                if (wtPanelEmpty) wtPanelEmpty.hidden = true;
                setInspectorDeletedChrome();
                return;
            }
            const taskObj = resolveInspectorTaskObject(code);
            setInspectorDeletedChrome();
            const rawCreated = taskObj && typeof taskObj.created_at === 'string' && taskObj.created_at.trim()
                ? taskObj.created_at.trim()
                : (taskObj && typeof taskObj.created === 'string' ? taskObj.created.trim() : '');
            const rawStarted = taskObj && typeof taskObj.started_at === 'string' ? taskObj.started_at.trim() : '';

            if (createdEl) {
                createdEl.textContent = rawCreated ? ('Created: ' + formatIsoTimestamp(rawCreated)) : 'Created: -';
                createdEl.title = rawCreated ? ('Task created at: ' + rawCreated) : 'Task creation timestamp unavailable';
            }
            if (rawStarted) {
                startedEl.textContent = 'Started: ' + formatIsoTimestamp(rawStarted);
                startedEl.title = 'Started (first Start press): ' + rawStarted;
            } else {
                startedEl.textContent = 'Not started';
                startedEl.title = rawCreated
                    ? 'Start button has not been pressed yet (Created: ' + rawCreated + ')'
                    : 'Start button has not been pressed yet';
            }

            if (backlogEl) {
                let backlogMs = (taskObj && typeof taskObj.backlog_duration_ms === 'number') ? taskObj.backlog_duration_ms : null;
                if (backlogMs === null && rawCreated) {
                    const cMs = Date.parse(rawCreated.length === 10 ? (rawCreated + 'T00:00:00Z') : rawCreated);
                    const sMs = rawStarted ? Date.parse(rawStarted) : Date.now();
                    if (!Number.isNaN(cMs) && !Number.isNaN(sMs) && sMs >= cMs) {
                        backlogMs = sMs - cMs;
                    }
                }
                if (backlogMs !== null && backlogMs >= 0) {
                    backlogEl.textContent = 'Backlog: ' + formatDurationMs(backlogMs);
                    backlogEl.title = rawStarted
                        ? 'Neglected in backlog for ' + formatDurationMs(backlogMs) + ' before Start was pressed'
                        : 'Currently neglected in backlog for ' + formatDurationMs(backlogMs);
                } else {
                    backlogEl.textContent = 'Backlog: -';
                }
            }

            if (blockedEl) {
                const blockedMs = (taskObj && typeof taskObj.blocked_duration_ms === 'number') ? taskObj.blocked_duration_ms : 0;
                const isBlockedNow = Boolean(taskObj && taskObj.blocked_since);
                if (blockedMs > 0 || isBlockedNow) {
                    blockedEl.style.display = 'inline-flex';
                    blockedEl.textContent = 'Blocked: ' + formatDurationMs(blockedMs) + (isBlockedNow ? ' (now)' : '');
                    blockedEl.title = isBlockedNow
                        ? 'Currently blocked since ' + taskObj.blocked_since + ' (total: ' + formatDurationMs(blockedMs) + ')'
                        : 'Total cumulative time spent blocked: ' + formatDurationMs(blockedMs);
                } else {
                    blockedEl.style.display = 'none';
                }
            }

            const wtPanel = document.getElementById('inspector-worktree-panel');
            if (wtPanel) {
                const wtName = taskObj && typeof taskObj.worktree_name === 'string' ? taskObj.worktree_name.trim() : '';
                const showWt = Boolean(wtName && wtName !== 'main');
                wtPanel.hidden = !showWt;
                if (showWt) {
                    const branchEl = document.getElementById('inspector-wt-branch');
                    const pathEl = document.getElementById('inspector-wt-path');
                    const integrateEl = document.getElementById('inspector-wt-integrate');
                    const mergedRow = document.getElementById('inspector-wt-merged-row');
                    const mergedEl = document.getElementById('inspector-wt-merged');
                    const branch = taskObj.branch && String(taskObj.branch).trim() ? String(taskObj.branch).trim() : '—';
                    const path = taskObj.worktree_path && String(taskObj.worktree_path).trim() ? String(taskObj.worktree_path).trim() : '—';
                    if (branchEl) branchEl.textContent = branch;
                    if (pathEl) {
                        pathEl.textContent = path;
                        pathEl.title = path;
                    }
                    const integrates = taskObj.merge_on_complete !== false;
                    if (integrateEl) integrateEl.textContent = integrates ? 'On' : 'Off';
                    const mergedAt = taskObj.merged_at && String(taskObj.merged_at).trim() ? String(taskObj.merged_at).trim() : '';
                    if (mergedRow) mergedRow.hidden = !mergedAt;
                    if (mergedEl) mergedEl.textContent = mergedAt ? formatIsoTimestamp(mergedAt) : '—';
                }
            }
        }

        function updateInspectorDeleteButtonState(code) {
            const btn = document.getElementById('inspector-delete-btn');
            if (!btn) return;
            if (window.inspectorViewDeleted) {
                btn.disabled = true;
                btn.style.display = 'none';
                return;
            }
            btn.style.display = '';
            const blocked = isTaskCodeInProgress(code);
            btn.disabled = blocked;
            btn.style.opacity = blocked ? '0.35' : '1';
            btn.style.cursor = blocked ? 'not-allowed' : 'pointer';
            btn.title = blocked ? 'Cannot delete task while in progress' : 'Delete task';
        }

        function toggleInspectorFullscreen() {
            const card = document.getElementById('log-inspector-card');
            const btn = document.getElementById('inspector-fullscreen-btn');
            const icon = document.getElementById('inspector-fullscreen-icon');
            if (!card) return;
            const isFull = card.classList.toggle('fullscreen');
            if (btn) {
                btn.title = isFull ? 'Restore modal width' : 'Expand to full width';
                btn.setAttribute('aria-label', btn.title);
            }
            if (icon) {
                icon.innerHTML = isFull
                    ? '<path d="M4 14h6v6M20 10h-6V4M14 10l7-7M10 14l-7 7"/>'
                    : '<path d="M15 3h6v6M9 21H3v-6M21 3l-7 7M3 21l7-7"/>';
            }
        }

        function handleCardClick(code, e) {
            if (e && e.target && e.target.closest('button, a, input, select, textarea, .agent-picker-wrap, .card-actions')) {
                return;
            }
            openLogInspector(code);
        }

        function openLogInspector(code, repoId, opts) {
            disconnectLiveStream();
            inspectorSessionId += 1;
            inspectorRefreshSeq += 1;
            const sessionId = inspectorSessionId;
            const options = opts && typeof opts === 'object' ? opts : {};
            window.inspectorViewDeleted = Boolean(options.deleted);
            window.inspectorDeletedTaskMeta = options.taskMeta || null;
            currentInspectorTask = code;
            currentInspectorRepoId = (typeof repoId === 'string' && repoId.trim()) ? repoId.trim() : (window.activeTaskRepoId || null);
            resetInspectorViewState(code);
            updateInspectorDeleteButtonState(code);
            updateInspectorStartDate(code);
            document.getElementById('log-inspector-modal').classList.add('open');
            refreshInspector();
            if (!window.inspectorViewDeleted) {
                connectLiveStream(code, sessionId);
            } else {
                const ind = document.getElementById('live-indicator');
                if (ind) ind.style.display = 'none';
            }
        }

        function openDeletedTaskInspector(code) {
            const norm = String(code || '').trim().toUpperCase();
            const items = Array.isArray(window.lastBinTasks) ? window.lastBinTasks : [];
            const taskMeta = items.find(t => String(t.code || '').trim().toUpperCase() === norm) || { code: code };
            closeBinModal();
            openLogInspector(code, null, { deleted: true, taskMeta: taskMeta });
        }

        function restoreTaskFromInspector() {
            if (!currentInspectorTask) return;
            const code = currentInspectorTask;
            restoreTask(code);
            closeLogInspector();
        }

        function closeLogInspector() {
            inspectorSessionId += 1;
            inspectorRefreshSeq += 1;
            disconnectLiveStream();
            document.getElementById('log-inspector-modal').classList.remove('open');
            currentInspectorTask = null;
            currentInspectorRepoId = null;
            window.inspectorViewDeleted = false;
            window.inspectorDeletedTaskMeta = null;
            resetInspectorViewState(null);
            setInspectorDeletedChrome();
        }

        function connectLiveStream(code, sessionId) {
            disconnectLiveStream();
            if (typeof EventSource === 'undefined') return;
            const activeSession = sessionId !== undefined ? sessionId : inspectorSessionId;

            try {
                const sse = new EventSource(taskApiUrl(code, '/stream', currentInspectorRepoId));
                liveEventSource = sse;
                const ind = document.getElementById('live-indicator');

                sse.addEventListener('connected', () => {
                    if (!isCurrentInspectorSession(activeSession, code) || liveEventSource !== sse) return;
                    if (ind) ind.style.display = 'inline-flex';
                });

                sse.addEventListener('run_active', e => {
                    if (!isCurrentInspectorSession(activeSession, code) || liveEventSource !== sse) return;
                    try {
                        const data = JSON.parse(e.data);
                        if (data && data.run_id) {
                            if (currentInspectorLogs.length > 0 && currentInspectorLogs[0].run_id !== data.run_id) {
                                currentInspectorLogs = [];
                                renderInspectorTabs();
                            }
                        }
                    } catch (err) {}
                });

                sse.addEventListener('run_transition', e => {
                    if (!isCurrentInspectorSession(activeSession, code) || liveEventSource !== sse) return;
                    try {
                        const data = JSON.parse(e.data);
                        if (data && data.run_id) {
                            currentInspectorLogs = [];
                            liveInspectorPhaseUpdates = {};
                            currentInspectorPhaseIndex = 0;
                            renderInspectorStepsTable();
                            renderInspectorTabs();
                            const content = document.getElementById('inspector-phase-content');
                            if (content) {
                                content.innerHTML = '<div class="empty-placeholder">New execution run (' + escapeHtml(data.run_id) + ') started…</div>';
                            }
                        }
                    } catch (err) {}
                });

                sse.addEventListener('status', e => {
                    if (!isCurrentInspectorSession(activeSession, code) || liveEventSource !== sse) return;
                    try {
                        const data = JSON.parse(e.data);
                        if (data && data.status) {
                            const upperStatus = String(data.status).toUpperCase();
                            const badge = document.getElementById('inspector-status-badge');
                            if (badge) {
                                badge.textContent = upperStatus;
                            }
                            const kpiStatus = document.getElementById('kpi-status');
                            if (kpiStatus) {
                                kpiStatus.textContent = upperStatus;
                            }
                            renderInspectorStepsTable();
                        }
                    } catch (err) {}
                });

                sse.addEventListener('phase_log', e => {
                    if (!isCurrentInspectorSession(activeSession, code) || liveEventSource !== sse) return;
                    try {
                        const log = JSON.parse(e.data);
                        if (log && log.phase) {
                            if (ind) ind.style.display = 'inline-flex';
                            if (currentInspectorLogs.length > 0 && currentInspectorLogs[0].run_id !== log.run_id) {
                                currentInspectorLogs = [];
                                liveInspectorPhaseUpdates = {};
                                currentInspectorPhaseIndex = 0;
                            }
                            const normPhase = normalizeInspectorStageName(log.phase);
                            if (normPhase) {
                                liveInspectorPhaseUpdates[normPhase] = log;
                            }
                            const existingIdx = currentInspectorLogs.findIndex(l => l.id === log.id || (l.phase === log.phase && l.run_id === log.run_id));
                            if (existingIdx >= 0) {
                                currentInspectorLogs[existingIdx] = log;
                            } else {
                                currentInspectorLogs.push(log);
                            }
                            const phasesEl = document.getElementById('kpi-phases');
                            if (phasesEl) {
                                const prevCount = parseInt(phasesEl.textContent, 10) || 0;
                                if (currentInspectorLogs.length > prevCount) {
                                    phasesEl.textContent = String(currentInspectorLogs.length);
                                }
                            }
                            renderInspectorStepsTable();
                            renderInspectorTabs();
                            selectInspectorPhase(currentInspectorPhaseIndex);
                        }
                    } catch (err) {}
                });

                sse.onerror = () => {
                    if (!isCurrentInspectorSession(activeSession, code) || liveEventSource !== sse) return;
                    if (ind) ind.style.display = 'none';
                };
            } catch (err) {}
        }

        function disconnectLiveStream() {
            if (liveEventSource) {
                liveEventSource.close();
                liveEventSource = null;
            }
            const ind = document.getElementById('live-indicator');
            if (ind) ind.style.display = 'none';
        }

        function formatDurationMs(ms) {
            if (typeof ms !== 'number' || !Number.isFinite(ms) || ms <= 0) return '0s';
            if (ms < 1000) return Math.round(ms) + 'ms';
            if (ms < 60000) return (ms / 1000).toFixed(1) + 's';
            const totalSecs = Math.floor(ms / 1000);
            if (totalSecs < 3600) {
                return Math.floor(totalSecs / 60) + 'm ' + (totalSecs % 60) + 's';
            }
            const hours = Math.floor(totalSecs / 3600);
            const mins = Math.floor((totalSecs % 3600) / 60);
            return hours + 'h ' + mins + 'm';
        }

        function normalizeInspectorStageName(phase) {
            if (!phase || typeof phase !== 'string') return '';
            let name = phase.trim().toLowerCase();
            if (name === 'commit') name = 'git-commit';
            if (name === 'impl') name = 'implement';
            if (name === 'req') name = 'requirement';
            return name;
        }

        function normalizeStepStatus(raw, entry) {
            let st = (raw || '').toString().toLowerCase().trim();
            if (st === 'completed' || st === 'passed' || st === 'pass') st = 'complete';
            else if (st === 'fail' || st === 'error') st = 'failed';
            else if (st === 'in_progress' || st === 'active') st = 'running';
            if (entry) {
                const verdict = (entry.verdict || '').toString().toUpperCase().trim();
                if (verdict === 'FAIL') return 'failed';
                if ((!st || st === 'running') && (entry.completed_at || entry.completed)) {
                    return 'complete';
                }
            }
            return st || 'pending';
        }

        function formatStepDuration(status, durationMs, startedRaw, finishedRaw, nowMs) {
            if (status === 'pending' || status === 'skipped') return '-';
            if (typeof durationMs === 'number' && Number.isFinite(durationMs) && durationMs >= 0) {
                return formatDurationMs(durationMs);
            }
            const startMs = typeof startedRaw === 'string' && startedRaw.trim() ? Date.parse(startedRaw) : NaN;
            const endMs = typeof finishedRaw === 'string' && finishedRaw.trim() ? Date.parse(finishedRaw) : NaN;
            if (Number.isFinite(startMs) && Number.isFinite(endMs) && endMs >= startMs) {
                return formatDurationMs(endMs - startMs);
            }
            if (status === 'running' && Number.isFinite(startMs) && Number.isFinite(nowMs) && nowMs >= startMs) {
                return formatDurationMs(nowMs - startMs);
            }
            return '-';
        }

        function getStageActionPolicy(row, lastNonPendingIdx) {
            if (!row || row.stage === 'task' || row.rawStatus === 'pending' || row.rawStatus === 'skipped') {
                return { canPass: false, canFail: false, canRerun: false };
            }
            if (row.idx !== lastNonPendingIdx) {
                return { canPass: false, canFail: false, canRerun: false };
            }
            if (row.rawStatus === 'failed' || row.rawStatus === 'running') {
                return { canPass: true, canFail: true, canRerun: true };
            }
            if (row.rawStatus === 'complete') {
                if (row.stage === 'git-commit') {
                    return { canPass: false, canFail: false, canRerun: false };
                }
                return { canPass: false, canFail: true, canRerun: true };
            }
            return { canPass: false, canFail: false, canRerun: false };
        }

        let diagramSequence = 0;
        if (window.mermaid) mermaid.initialize({
            startOnLoad: false, securityLevel: 'strict', suppressErrorRendering: true, htmlLabels: false,
            deterministicIds: true, deterministicIDSeed: 'dusky',
            flowchart: { htmlLabels: false },
            secure: ['secure', 'securityLevel', 'startOnLoad', 'maxTextSize', 'maxEdges', 'suppressErrorRendering', 'htmlLabels', 'flowchart']
        });

        function restrictMarkdownLinksToNavigableUrls(container) {
            container.querySelectorAll('a').forEach(a => {
                const href = a.getAttribute('href') || '';
                if (!/^(https?:|mailto:|#)/i.test(href)) a.removeAttribute('href');
                a.setAttribute('rel', 'noopener noreferrer');
            });
        }

        function replaceEmbeddedImagesWithAltLabels(container) {
            container.querySelectorAll('img').forEach(img => {
                const label = document.createElement('span');
                label.textContent = img.alt || 'Image';
                img.replaceWith(label);
            });
        }

        async function renderMarkdown(container, source) {
            if (!window.marked || !window.DOMPurify) {
                container.textContent = source;
                return;
            }
            if (container.classList && typeof container.classList.add === 'function') {
                container.classList.add('markdown-body');
            } else {
                container.className = 'markdown-body';
            }
            container.innerHTML = DOMPurify.sanitize(marked.parse(source, {gfm:true, breaks:false}), {USE_PROFILES: {html:true}});
            restrictMarkdownLinksToNavigableUrls(container);
            replaceEmbeddedImagesWithAltLabels(container);
            if (!window.mermaid) return;
            for (const code of container.querySelectorAll('pre > code.language-mermaid')) {
                try {
                    const diagram = await mermaid.render('dusky-diagram-' + (++diagramSequence), code.textContent);
                    const rendered = document.createElement('div');
                    rendered.innerHTML = DOMPurify.sanitize(diagram.svg, {USE_PROFILES: {svg:true, svgFilters:true}});
                    code.parentElement.replaceWith(rendered);
                } catch (err) {
                    const message = document.createElement('p');
                    message.textContent = 'Diagram could not be rendered; source is shown below.';
                    code.parentElement.before(message);
                }
            }
        }

        function formatArtifactTimestamp(ms) {
            if (!ms || ms <= 0) return '';
            try {
                const d = new Date(ms);
                if (isNaN(d.getTime())) return '';
                return new Intl.DateTimeFormat(undefined, {
                    year: 'numeric',
                    month: 'short',
                    day: '2-digit',
                    hour: '2-digit',
                    minute: '2-digit',
                    second: '2-digit',
                }).format(d);
            } catch (e) {
                return '';
            }
        }

        function getArtifactStageRank(f) {
            const p = (f.path || '').toLowerCase();
            if (p.includes('requirement')) return 10;
            if (p.includes('audit') || p.includes('observation') || p.includes('constraint')) return 15;
            if (p.includes('research') || p.includes('strategy')) return 20;
            if (p.includes('voting') || p.includes('plan') || p.includes('decision')) return 25;
            if (p.includes('design')) return 30;
            if (p.includes('phase-') || p.includes('implement')) return 40;
            if (p.includes('validation')) return 45;
            if (p.includes('verify')) return 50;
            if (p.includes('review')) return 60;
            if (p.includes('ac.md') || p.includes('dod.md')) return 70;
            if (p.includes('commentary')) return 75;
            return 80;
        }

        function compareArtifactsByOrder(a, b, mode) {
            const ma = (a.modified_ms && a.modified_ms > 0) ? a.modified_ms : 0;
            const mb = (b.modified_ms && b.modified_ms > 0) ? b.modified_ms : 0;
            const ra = getArtifactStageRank(a);
            const rb = getArtifactStageRank(b);
            if (mode === 'stage') {
                if (ra !== rb) return ra - rb;
                if (ma !== mb) return ma - mb;
                return (a.path || '').localeCompare(b.path || '');
            }
            if (ma > 0 && mb > 0 && ma !== mb) {
                return mode === 'desc' ? (mb - ma) : (ma - mb);
            }
            if (ra !== rb) {
                return mode === 'desc' ? (rb - ra) : (ra - rb);
            }
            return (a.path || '').localeCompare(b.path || '');
        }

        function toggleAllArtifactsAccordion() {
            const cards = document.querySelectorAll('#inspector-artifacts .artifact-card');
            if (!cards.length) return;
            const hasCollapsed = Array.from(cards).some(c => c.classList.contains('collapsed'));
            cards.forEach(c => {
                if (hasCollapsed) {
                    c.classList.remove('collapsed');
                    const h = c.querySelector('.artifact-card-header');
                    if (h) h.setAttribute('aria-expanded', 'true');
                } else {
                    c.classList.add('collapsed');
                    const h = c.querySelector('.artifact-card-header');
                    if (h) h.setAttribute('aria-expanded', 'false');
                }
            });
            updateToggleAllArtifactsButton();
        }

        function updateToggleAllArtifactsButton() {
            const btn = document.getElementById('btn-toggle-all-artifacts');
            if (!btn) return;
            const cards = document.querySelectorAll('#inspector-artifacts .artifact-card');
            if (!cards.length) {
                btn.style.display = 'none';
                return;
            }
            btn.style.display = 'inline-flex';
            const hasCollapsed = Array.from(cards).some(c => c.classList.contains('collapsed'));
            const label = hasCollapsed ? 'Expand all task files' : 'Collapse all task files';
            btn.title = label;
            btn.setAttribute('aria-label', label);
            btn.innerHTML = hasCollapsed
                ? '<svg class="ui-icon" style="width:14px;height:14px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="7 13 12 18 17 13"/><polyline points="7 6 12 11 17 6"/></svg>'
                : '<svg class="ui-icon" style="width:14px;height:14px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="17 11 12 6 7 11"/><polyline points="17 18 12 13 7 18"/></svg>';
        }

        function renderInspectorArtifactsList() {
            const container = document.getElementById('inspector-artifacts');
            if (!container) return;
            container.replaceChildren();
            const files = Array.isArray(currentInspectorArtifacts) ? currentInspectorArtifacts : [];
            if (!files.length) {
                container.textContent = 'No task files recorded yet.';
                updateToggleAllArtifactsButton();
                return;
            }

            const sortSelect = document.getElementById('artifact-sort-order');
            const sortMode = sortSelect ? sortSelect.value : 'asc';
            const isMd = f => /\.(md|markdown)$/i.test(f.path || '');
            const mdFiles = files.filter(isMd).slice().sort((a, b) => compareArtifactsByOrder(a, b, sortMode));
            const otherFiles = files.filter(f => !isMd(f)).slice().sort((a, b) => compareArtifactsByOrder(a, b, sortMode));

            mdFiles.forEach((file, idx) => {
                const num = idx + 1;
                const card = document.createElement('div');
                card.className = 'artifact-card';

                const shouldCollapseByDefault = idx > 0;
                if (shouldCollapseByDefault) {
                    card.classList.add('collapsed');
                }

                const header = document.createElement('div');
                header.className = 'artifact-card-header';
                header.setAttribute('role', 'button');
                header.setAttribute('tabindex', '0');
                header.setAttribute('aria-expanded', shouldCollapseByDefault ? 'false' : 'true');
                header.title = 'Click to open or collapse';

                const tsStr = formatArtifactTimestamp(file.modified_ms);
                const tsBadgeHtml = tsStr
                    ? '<span class="artifact-time" title="File created / last updated timestamp">🕒 ' + escapeHtml(tsStr) + '</span>'
                    : '';

                const chevronSvg = '<svg class="artifact-accordion-chevron ui-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="6 9 12 15 18 9"></polyline></svg>';

                const titleSpan = document.createElement('div');
                titleSpan.style.cssText = 'display:flex; align-items:center; gap:0.5rem; font-weight:600; flex-wrap:wrap;';
                titleSpan.innerHTML = chevronSvg + '<span class="artifact-badge-num" title="Toggle section #' + num + '">#' + num + '</span> <span>' + escapeHtml(file.path) + '</span> ' + tsBadgeHtml;

                const toggleAccordion = () => {
                    const isCollapsed = card.classList.toggle('collapsed');
                    header.setAttribute('aria-expanded', isCollapsed ? 'false' : 'true');
                    updateToggleAllArtifactsButton();
                };

                header.onclick = (e) => {
                    if (e.target.closest('button') || e.target.closest('a')) return;
                    toggleAccordion();
                };

                header.onkeydown = (e) => {
                    if (e.key === 'Enter' || e.key === ' ') {
                        if (e.target.closest('button')) return;
                        e.preventDefault();
                        toggleAccordion();
                    }
                };

                const actions = document.createElement('div');
                actions.style.cssText = 'display:flex; gap:0.35rem; align-items:center;';
                actions.onclick = (e) => e.stopPropagation();

                const btnPreview = document.createElement('button');
                btnPreview.type = 'button';
                btnPreview.className = 'btn-card-action btn-secondary icon-action-btn';
                btnPreview.title = 'Preview rendered Markdown';
                btnPreview.setAttribute('aria-label', 'Preview');
                btnPreview.innerHTML = '<svg class="ui-icon" style="width:14px;height:14px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"/><circle cx="12" cy="12" r="3"/></svg>';

                const btnSource = document.createElement('button');
                btnSource.type = 'button';
                btnSource.className = 'btn-card-action btn-secondary icon-action-btn';
                btnSource.title = 'View raw source';
                btnSource.setAttribute('aria-label', 'Source');
                btnSource.innerHTML = '<svg class="ui-icon" style="width:14px;height:14px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/></svg>';

                const btnCopy = document.createElement('button');
                btnCopy.type = 'button';
                btnCopy.className = 'btn-card-action btn-secondary icon-action-btn';
                btnCopy.title = 'Copy file contents';
                btnCopy.setAttribute('aria-label', 'Copy');
                btnCopy.innerHTML = '<svg class="ui-icon" style="width:14px;height:14px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="9" y="9" width="13" height="13" rx="2" ry="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>';
                btnCopy.onclick = (e) => {
                    e.stopPropagation();
                    navigator.clipboard.writeText(file.content)
                        .then(() => showToast('Copied ' + file.path, false))
                        .catch(() => showToast('Failed to copy', true));
                };

                actions.append(btnPreview, btnSource, btnCopy);
                header.append(titleSpan, actions);

                const body = document.createElement('div');
                body.className = 'artifact-body';

                const preview = document.createElement('div');
                const source = document.createElement('pre');
                source.className = 'terminal-block';
                source.textContent = file.content;
                source.hidden = true;

                renderMarkdown(preview, file.content);

                btnPreview.onclick = (e) => {
                    e.stopPropagation();
                    if (card.classList.contains('collapsed')) {
                        card.classList.remove('collapsed');
                        header.setAttribute('aria-expanded', 'true');
                        updateToggleAllArtifactsButton();
                    }
                    preview.hidden = false;
                    source.hidden = true;
                    btnPreview.style.background = 'var(--accent)';
                    btnPreview.style.color = 'var(--bg-base)';
                    btnSource.style.background = '';
                    btnSource.style.color = '';
                };
                btnSource.onclick = (e) => {
                    e.stopPropagation();
                    if (card.classList.contains('collapsed')) {
                        card.classList.remove('collapsed');
                        header.setAttribute('aria-expanded', 'true');
                        updateToggleAllArtifactsButton();
                    }
                    preview.hidden = true;
                    source.hidden = false;
                    btnSource.style.background = 'var(--accent)';
                    btnSource.style.color = 'var(--bg-base)';
                    btnPreview.style.background = '';
                    btnPreview.style.color = '';
                };

                btnPreview.style.background = 'var(--accent)';
                btnPreview.style.color = 'var(--bg-base)';

                const footerCollapse = document.createElement('div');
                footerCollapse.style.cssText = 'display:flex; justify-content:flex-end; padding:0.4rem 0.75rem; border-top:1px dashed var(--border); margin-top:0.75rem;';
                const btnBottomCollapse = document.createElement('button');
                btnBottomCollapse.type = 'button';
                btnBottomCollapse.className = 'btn-card-action btn-secondary icon-action-btn';
                btnBottomCollapse.title = 'Collapse section #' + num;
                btnBottomCollapse.setAttribute('aria-label', 'Collapse section #' + num);
                btnBottomCollapse.innerHTML = '<svg class="ui-icon" style="width:14px;height:14px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="18 15 12 9 6 15"/></svg>';
                btnBottomCollapse.onclick = (e) => {
                    e.stopPropagation();
                    toggleAccordion();
                    header.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
                };
                footerCollapse.append(btnBottomCollapse);

                body.append(preview, source, footerCollapse);
                card.append(header, body);
                container.append(card);
            });

            updateToggleAllArtifactsButton();

            if (otherFiles.length > 0) {
                const otherSection = document.createElement('details');
                otherSection.style.marginTop = '1rem';
                const otherSummary = document.createElement('summary');
                otherSummary.textContent = 'Other workspace files (' + otherFiles.length + ')';
                otherSection.append(otherSummary);
                otherFiles.forEach(file => {
                    const sub = document.createElement('div');
                    sub.style.cssText = 'margin:0.5rem 0; border:1px solid var(--border); border-radius:6px; padding:0.5rem;';
                    const title = document.createElement('div');
                    title.style.cssText = 'display:flex; justify-content:space-between; align-items:center; font-weight:600; font-size:0.75rem; margin-bottom:0.25rem;';
                    const tsStr = formatArtifactTimestamp(file.modified_ms);
                    title.innerHTML = '<span>' + escapeHtml(file.path) + '</span>' +
                        (tsStr ? '<span class="artifact-time">🕒 ' + escapeHtml(tsStr) + '</span>' : '');
                    const pre = document.createElement('pre');
                    pre.className = 'terminal-block';
                    pre.textContent = file.content;
                    sub.append(title, pre);
                    otherSection.append(sub);
                });
                container.append(otherSection);
            }
        }

        function parseStatusLogContent(raw) {
            const map = {};
            if (!raw || typeof raw !== 'string') return map;
            let currentStage = null;
            raw.split(/\r?\n/).forEach(line => {
                const trimmed = line.replace(/\s+$/, '');
                if (!trimmed || trimmed.trimStart().startsWith('#')) return;
                if (!/^\s/.test(line) && trimmed.endsWith(':')) {
                    let name = trimmed.slice(0, -1).trim().toLowerCase();
                    if (name === 'commit') name = 'git-commit';
                    if (name === 'impl') name = 'implement';
                    if (name === 'req') name = 'requirement';
                    currentStage = name;
                    if (!map[currentStage]) map[currentStage] = {};
                    return;
                }
                if (currentStage) {
                    const idx = trimmed.indexOf(':');
                    if (idx > 0) {
                        const k = trimmed.slice(0, idx).trim().toLowerCase();
                        const v = trimmed.slice(idx + 1).trim().replace(/^["']|["']$/g, '');
                        map[currentStage][k] = v;
                    }
                }
            });
            return map;
        }

        function formatIsoTimestamp(isoStr) {
            if (!isoStr || typeof isoStr !== 'string') return '-';
            const s = isoStr.trim();
            if (!s) return '-';
            if (/^\d{4}-\d{2}-\d{2}$/.test(s)) return s;
            const d = new Date(s);
            if (Number.isNaN(d.getTime())) {
                return s.replace('T', ' ').replace(/\.\d+Z$/, 'Z');
            }
            try {
                return new Intl.DateTimeFormat(undefined, {
                    year: 'numeric',
                    month: 'short',
                    day: '2-digit',
                    hour: '2-digit',
                    minute: '2-digit',
                    second: '2-digit',
                }).format(d);
            } catch (e) {
                return d.toLocaleString();
            }
        }

        function formatLocalDate(isoStr) {
            if (!isoStr || typeof isoStr !== 'string') return '';
            const s = isoStr.trim();
            if (!s) return '';
            const d = new Date(s.length === 10 ? (s + 'T00:00:00') : s);
            if (Number.isNaN(d.getTime())) return s.substring(0, 10);
            try {
                return new Intl.DateTimeFormat(undefined, {
                    year: 'numeric',
                    month: 'short',
                    day: '2-digit',
                }).format(d);
            } catch (e) {
                return d.toLocaleDateString();
            }
        }

        function computeInspectorStepRows() {
            const files = Array.isArray(currentInspectorArtifacts) ? currentInspectorArtifacts : [];
            const statusLogFile = files.find(f => {
                const p = (f.path || '').toLowerCase();
                return p === 'status.log' || p.endsWith('/status.log');
            });
            const statusMap = statusLogFile ? parseStatusLogContent(statusLogFile.content) : {};

            const logsByStage = {};
            if (Array.isArray(currentInspectorLogs)) {
                currentInspectorLogs.forEach(l => {
                    if (l && l.phase) {
                        const p = normalizeInspectorStageName(l.phase);
                        if (p) logsByStage[p] = l;
                    }
                });
            }
            if (currentInspectorAnalytics && Array.isArray(currentInspectorAnalytics.phase_timings)) {
                currentInspectorAnalytics.phase_timings.forEach(pt => {
                    if (pt && pt.phase) {
                        const p = normalizeInspectorStageName(pt.phase);
                        if (p && !logsByStage[p]) logsByStage[p] = pt;
                    }
                });
            }

            const hasTriage = Boolean(statusMap['triage'] || logsByStage['triage'] || liveInspectorPhaseUpdates['triage']);
            const hasDecompose = Boolean(statusMap['decompose'] || logsByStage['decompose'] || liveInspectorPhaseUpdates['decompose']);
            const hasResearch = Boolean(statusMap['research'] || logsByStage['research'] || liveInspectorPhaseUpdates['research']);
            const hasObservation = Boolean(statusMap['observation'] || logsByStage['observation'] || liveInspectorPhaseUpdates['observation']);
            const standardOrder = ['task'];
            if (hasTriage) standardOrder.push('triage');
            if (hasDecompose) standardOrder.push('decompose');
            standardOrder.push('requirement');
            if (hasResearch) standardOrder.push('research');
            standardOrder.push('design', 'implement', 'verify', 'review');
            if (hasObservation) standardOrder.push('observation');
            standardOrder.push('git-commit');
            const extraStages = Object.keys(statusMap)
                .concat(Object.keys(logsByStage))
                .concat(Object.keys(liveInspectorPhaseUpdates))
                .filter((st, idx, arr) => st && !standardOrder.includes(st) && arr.indexOf(st) === idx);
            const insertIdx = standardOrder.indexOf('verify');
            const allStages = standardOrder.slice(0, insertIdx).concat(extraStages).concat(standardOrder.slice(insertIdx));

            const allTasks = Array.isArray(window.lastLoadedTasks) ? window.lastLoadedTasks : [];
            const normInspectorCode = String(currentInspectorTask || '').toUpperCase();
            const taskObj = (currentInspectorRepoId
                ? allTasks.find(t => String(t.code || '').toUpperCase() === normInspectorCode && String(t.repo_id || '') === String(currentInspectorRepoId))
                : null)
                || allTasks.find(t => String(t.code || '').toUpperCase() === normInspectorCode);
            const activeStageByStatus = {
                REQUIREMENT_IN_PROGRESS: 'requirement',
                RESEARCH_IN_PROGRESS: 'research',
                DESIGN_IN_PROGRESS: 'design',
                IMPLEMENT_IN_PROGRESS: 'implement',
                VERIFY_IN_PROGRESS: 'verify',
                REVIEW_IN_PROGRESS: 'review',
                OBSERVATION_IN_PROGRESS: 'observation',
                COMMIT_IN_PROGRESS: 'git-commit',
            };
            const currentStatusKey = String((taskObj && taskObj.status) || '').trim().toUpperCase();
            const activeStageFromTaskStatus = activeStageByStatus[currentStatusKey] || null;
            const nowMs = Date.now();
            let prevFinished = taskObj && taskObj.started_at ? taskObj.started_at : null;

            const rows = allStages.map((stage, idx) => {
                const slEntry = statusMap[stage] || {};
                const logEntry = logsByStage[stage] || {};
                const liveEntry = liveInspectorPhaseUpdates[stage] || null;

                const slStatus = slEntry.status ? normalizeStepStatus(slEntry.status, slEntry) : null;
                const logStatus = (logEntry.status || logEntry.completed_at || logEntry.verdict)
                    ? normalizeStepStatus(logEntry.status, logEntry)
                    : null;
                const liveStatus = liveEntry ? normalizeStepStatus(liveEntry.status, liveEntry) : null;

                let rawStatus;
                if (liveStatus) {
                    rawStatus = liveStatus;
                } else if (slStatus && slStatus !== 'pending') {
                    rawStatus = slStatus;
                } else if (logStatus === 'running') {
                    rawStatus = 'running';
                } else if (activeStageFromTaskStatus === stage) {
                    rawStatus = 'running';
                } else {
                    rawStatus = slStatus || logStatus || 'pending';
                }

                const primaryLog = liveEntry || logEntry;
                let startedRaw = (liveEntry && liveEntry.started_at) || slEntry.started || slEntry.started_at || logEntry.started_at || null;
                let finishedRaw = (liveEntry && liveEntry.completed_at) || slEntry.completed || slEntry.completed_at || logEntry.completed_at || null;
                if (stage === 'task') {
                    const taskTimestamps = resolveTaskStartStageTimestamps(taskObj, rawStatus);
                    startedRaw = taskTimestamps.startedRaw;
                    finishedRaw = taskTimestamps.finishedRaw;
                } else if (!startedRaw && rawStatus === 'complete' && prevFinished) {
                    startedRaw = prevFinished;
                }
                if (rawStatus === 'pending' || rawStatus === 'running') {
                    finishedRaw = null;
                }
                if (startedRaw && finishedRaw) {
                    const sMs = Date.parse(startedRaw);
                    const fMs = Date.parse(finishedRaw);
                    if (!Number.isNaN(sMs) && !Number.isNaN(fMs) && fMs < sMs) {
                        finishedRaw = startedRaw;
                    }
                }
                if (finishedRaw) {
                    prevFinished = finishedRaw;
                }

                const durationMs = (rawStatus !== 'pending' && rawStatus !== 'running' && primaryLog && typeof primaryLog.duration_ms === 'number')
                    ? primaryLog.duration_ms
                    : null;
                const durationText = formatStepDuration(rawStatus, durationMs, startedRaw, finishedRaw, nowMs);
                const verdictVal = (liveEntry && liveEntry.verdict) || slEntry.verdict || logEntry.verdict || '';
                const commitVal = slEntry.commit || '';
                const rawProvider = (liveEntry && liveEntry.provider)
                    || logEntry.provider
                    || slEntry.agent
                    || slEntry.provider
                    || '';
                const agentProvider = isPlaceholderAgentProvider(rawProvider) ? '' : String(rawProvider).trim();
                const agentModel = String(
                    (liveEntry && liveEntry.model)
                    || logEntry.model
                    || slEntry.model
                    || ''
                ).trim();

                return {
                    idx,
                    stage,
                    rawStatus,
                    startedRaw,
                    finishedRaw,
                    durationText,
                    verdictVal,
                    commitVal,
                    agentProvider,
                    agentModel,
                };
            });

            let highestProgressedIdx = -1;
            rows.forEach(row => {
                if (row.stage !== 'task' && (row.rawStatus === 'complete' || row.rawStatus === 'failed' || row.rawStatus === 'running' || row.rawStatus === 'skipped')) {
                    highestProgressedIdx = Math.max(highestProgressedIdx, row.idx);
                }
            });
            const taskStatusUpper = String((taskObj && taskObj.status) || '').trim().toUpperCase();
            const taskMovedBeyondCreated = Boolean(
                highestProgressedIdx > 0
                || (taskObj && taskObj.started_at)
                || (taskStatusUpper && taskStatusUpper !== 'PENDING' && taskStatusUpper !== 'TASK_CREATED')
            );
            rows.forEach(row => {
                if (row.stage === 'task' && row.rawStatus === 'pending' && taskMovedBeyondCreated) {
                    row.rawStatus = 'complete';
                    if (taskObj && taskObj.started_at) {
                        row.startedRaw = taskObj.started_at;
                        row.finishedRaw = taskObj.started_at;
                    }
                    row.durationText = formatStepDuration(row.rawStatus, 0, row.startedRaw, row.finishedRaw, nowMs);
                }
                if (row.stage === 'requirement' && row.rawStatus === 'pending' && highestProgressedIdx > row.idx) {
                    row.rawStatus = 'complete';
                }
                if (row.rawStatus === 'complete' && !row.verdictVal) {
                    if (row.stage === 'task' || row.stage === 'requirement' || row.idx < highestProgressedIdx) {
                        row.verdictVal = 'PASS';
                    }
                }
            });

            let lastNonPendingIdx = -1;
            rows.forEach(row => {
                if (row.stage !== 'task' && (row.rawStatus === 'complete' || row.rawStatus === 'failed' || row.rawStatus === 'running')) {
                    lastNonPendingIdx = row.idx;
                }
            });
            return { rows, lastNonPendingIdx };
        }

        function collectFallbackAgentHistoryFromStatusLog() {
            const files = Array.isArray(currentInspectorArtifacts) ? currentInspectorArtifacts : [];
            const statusLogFile = files.find(f => {
                const p = (f.path || '').toLowerCase();
                return p === 'status.log' || p.endsWith('/status.log');
            });
            const statusMap = statusLogFile ? parseStatusLogContent(statusLogFile.content) : {};
            const entries = [];
            const taskMeta = statusMap['task'] || {};
            if (taskMeta.agent_history) {
                String(taskMeta.agent_history).split(';').forEach(tok => {
                    const clean = tok.trim();
                    const colon = clean.indexOf(':');
                    if (colon <= 0) return;
                    const phase = clean.slice(0, colon).trim();
                    const rest = clean.slice(colon + 1).trim();
                    const atIdx = rest.indexOf('@');
                    const provider = (atIdx >= 0 ? rest.slice(0, atIdx) : rest).trim();
                    const model = atIdx >= 0 ? rest.slice(atIdx + 1).trim() : '';
                    if (isPlaceholderAgentProvider(provider)) return;
                    const prev = entries[entries.length - 1];
                    if (prev && prev.run_id === 'prior-cli-run' && prev.provider === provider && (prev.model || '') === model) {
                        if (!prev.phases.includes(phase)) prev.phases.push(phase);
                    } else {
                        entries.push({
                            run_id: 'prior-cli-run',
                            provider,
                            model: model || null,
                            status: 'rolled_back',
                            started_at: '',
                            duration_ms: null,
                            phases: [phase],
                        });
                    }
                });
            }
            const orderedStages = ['requirement', 'research', 'design', 'implement', 'verify', 'review', 'observation', 'git-commit'];
            orderedStages.forEach(st => {
                const rec = statusMap[st];
                if (!rec) return;
                const provider = String(rec.agent || rec.provider || '').trim();
                if (isPlaceholderAgentProvider(provider)) return;
                const model = String(rec.model || '').trim();
                const prev = entries[entries.length - 1];
                if (prev && prev.run_id === 'status-log' && prev.provider === provider && (prev.model || '') === model) {
                    if (!prev.phases.includes(st)) prev.phases.push(st);
                } else {
                    entries.push({
                        run_id: 'status-log',
                        provider,
                        model: model || null,
                        status: rec.status || 'complete',
                        started_at: rec.completed || '',
                        duration_ms: null,
                        phases: [st],
                    });
                }
            });
            return entries;
        }

        function selectInspectorRunHistory(runId) {
            if (!currentInspectorTask) return;
            const code = currentInspectorTask;
            const sessionId = inspectorSessionId;
            currentInspectorSelectedRunId = runId || null;
            const suffix = currentInspectorSelectedRunId
                ? ('/logs?run_id=' + encodeURIComponent(currentInspectorSelectedRunId))
                : '/logs';
            duskyFetch(taskApiUrl(code, suffix))
                .then(r => r.ok ? r.json() : Promise.reject(new Error('Unable to load run logs')))
                .then(logs => {
                    if (!isCurrentInspectorSession(sessionId, code)) return;
                    currentInspectorLogs = Array.isArray(logs) ? logs : [];
                    currentInspectorPhaseIndex = 0;
                    renderInspectorAgentHistory();
                    renderInspectorTabs();
                    const entries = getInspectorPhaseEntries();
                    if (entries.length > 0) {
                        selectInspectorPhase(0);
                    }
                })
                .catch(err => {
                    showToast(err.message || 'Failed to switch run logs', true);
                });
        }

        function renderInspectorAgentHistory() {
            const pillEl = document.getElementById('inspector-agents-pill');
            const panelEl = document.getElementById('inspector-agent-history-panel');

            const apiHistory = (currentInspectorAnalytics && Array.isArray(currentInspectorAnalytics.agent_history))
                ? currentInspectorAnalytics.agent_history.filter(h => h && !isPlaceholderAgentProvider(h.provider))
                : [];
            const history = apiHistory.length > 0 ? apiHistory : collectFallbackAgentHistoryFromStatusLog();

            const distinctShort = [];
            const distinctFull = [];
            history.forEach(entry => {
                const p = String(entry.provider || '').trim();
                const full = formatInspectorAgentLabel(p, entry.model);
                if (p && !distinctShort.includes(p)) distinctShort.push(p);
                if (full && !distinctFull.includes(full)) distinctFull.push(full);
            });

            if (pillEl) {
                if (distinctFull.length === 0) {
                    pillEl.hidden = true;
                } else {
                    pillEl.hidden = false;
                    if (distinctFull.length === 1) {
                        pillEl.textContent = 'Agent: ' + distinctFull[0];
                    } else {
                        pillEl.textContent = 'Agents: ' + distinctShort.join(' → ');
                    }
                    pillEl.title = 'Agent execution history: ' + distinctFull.join(' → ');
                }
            }

            if (!panelEl) return;
            if (history.length === 0) {
                panelEl.hidden = true;
                panelEl.innerHTML = '';
                return;
            }

            const inspectableRunIds = [];
            history.forEach(h => {
                const rid = String(h.run_id || '');
                if (rid && rid !== 'status-log' && rid !== 'prior-cli-run' && !inspectableRunIds.includes(rid)) {
                    inspectableRunIds.push(rid);
                }
            });
            const latestInspectableRunId = inspectableRunIds.length > 0
                ? inspectableRunIds[inspectableRunIds.length - 1]
                : null;
            const activeRunId = currentInspectorSelectedRunId || latestInspectableRunId;

            const chipsHtml = history.map((entry, idx) => {
                const label = formatInspectorAgentLabel(entry.provider, entry.model) || entry.provider;
                const phasesText = Array.isArray(entry.phases) && entry.phases.length > 0
                    ? entry.phases.join(', ')
                    : 'run';
                const statusLower = String(entry.status || '').toLowerCase();
                let statusColor = 'var(--text-dim)';
                if (statusLower === 'completed' || statusLower === 'complete') statusColor = '#10b981';
                else if (statusLower === 'failed' || statusLower === 'fail') statusColor = '#ef4444';
                else if (statusLower === 'running' || statusLower === 'in_progress') statusColor = 'var(--accent)';
                else if (statusLower === 'rolled_back') statusColor = '#f59e0b';

                const durPart = (typeof entry.duration_ms === 'number' && entry.duration_ms > 0)
                    ? (' · ' + formatDurationMs(entry.duration_ms))
                    : '';
                const tsPart = entry.started_at ? (' · ' + formatIsoTimestamp(entry.started_at)) : '';
                const rid = String(entry.run_id || '');
                const isInspectable = Boolean(rid && rid !== 'status-log' && rid !== 'prior-cli-run' && inspectableRunIds.length > 1);
                const isActive = Boolean(isInspectable && activeRunId === rid);
                const inner =
                    '<div class="agent-history-chip-top">' +
                        '<span style="color:var(--text-dim); font-size:0.68rem;">#' + (idx + 1) + '</span>' +
                        '<span>' + escapeHtml(label) + '</span>' +
                        '<span style="font-size:0.66rem; color:' + statusColor + '; text-transform:uppercase;">' + escapeHtml(entry.status || 'recorded') + '</span>' +
                    '</div>' +
                    '<div class="agent-history-chip-meta">' +
                        escapeHtml(phasesText + durPart + tsPart) +
                    '</div>';

                if (isInspectable) {
                    const targetArg = (rid === latestInspectableRunId) ? '' : rid;
                    return '<button type="button" class="agent-history-chip' + (isActive ? ' active' : '') + '" data-select-run-id="' + escapeHtml(targetArg) + '" title="View phase transcripts from run ' + escapeHtml(rid) + '">' + inner + '</button>';
                }
                return '<div class="agent-history-chip">' + inner + '</div>';
            }).join('');

            const resetBtnHtml = (currentInspectorSelectedRunId && latestInspectableRunId && currentInspectorSelectedRunId !== latestInspectableRunId)
                ? '<button type="button" class="btn-card-action btn-secondary" style="font-size:0.7rem; padding:0.15rem 0.5rem;" data-select-run-id="">Viewing historical run · Return to latest</button>'
                : '';

            panelEl.hidden = false;
            panelEl.innerHTML =
                '<div class="agent-history-header">' +
                    '<span class="agent-history-title">Agent Execution History (' + history.length + ')</span>' +
                    resetBtnHtml +
                '</div>' +
                '<div class="agent-history-list">' + chipsHtml + '</div>';

            panelEl.querySelectorAll('button[data-select-run-id]').forEach(btn => {
                btn.onclick = () => {
                    const target = btn.getAttribute('data-select-run-id') || null;
                    selectInspectorRunHistory(target);
                };
            });
        }

        function renderInspectorStepsTable() {
            const container = document.getElementById('inspector-steps-table-container');
            if (!container) return;

            updateInspectorStartDate(currentInspectorTask);
            renderInspectorAgentHistory();
            const { rows, lastNonPendingIdx } = computeInspectorStepRows();

            const rowsHtml = rows.map(row => {
                const { idx, stage, rawStatus, startedRaw, finishedRaw, durationText, verdictVal, commitVal, agentProvider, agentModel } = row;
                let pillStyle = 'background:rgba(148,163,184,0.16); color:var(--text-dim); border:1px solid rgba(148,163,184,0.3);';
                let statusIcon = '○';
                if (rawStatus === 'complete') {
                    pillStyle = 'background:rgba(16,185,129,0.16); color:#10b981; border:1px solid rgba(16,185,129,0.4);';
                    statusIcon = '✓';
                } else if (rawStatus === 'failed' || rawStatus === 'fail') {
                    pillStyle = 'background:rgba(239,68,68,0.16); color:#ef4444; border:1px solid rgba(239,68,68,0.4);';
                    statusIcon = '✕';
                } else if (rawStatus === 'running' || rawStatus === 'in_progress') {
                    pillStyle = 'background:rgba(56,189,248,0.18); color:var(--accent); border:1px solid rgba(56,189,248,0.45);';
                    statusIcon = '⚡';
                } else if (rawStatus === 'skipped') {
                    pillStyle = 'background:rgba(148,163,184,0.12); color:var(--text-dim); border:1px dashed var(--border);';
                    statusIcon = '↷';
                }

                let detailHtml = '-';
                if (verdictVal) {
                    const vUp = verdictVal.toUpperCase();
                    const vCol = vUp === 'PASS' ? '#10b981' : (vUp === 'FAIL' ? '#ef4444' : 'var(--text-dim)');
                    detailHtml = '<span style="font-weight:700; color:' + vCol + ';">' + escapeHtml(vUp) + '</span>';
                    if (commitVal && commitVal !== 'none') {
                        detailHtml += ' <code style="font-size:0.7rem; color:var(--text-dim);">(' + escapeHtml(commitVal) + ')</code>';
                    }
                } else if (commitVal && commitVal !== 'none') {
                    detailHtml = '<code style="font-size:0.72rem; color:var(--accent);">' + escapeHtml(commitVal) + '</code>';
                }

                const policy = getStageActionPolicy(row, lastNonPendingIdx);
                const actionButtons = [];
                if (policy.canPass) {
                    actionButtons.push('<button type="button" class="btn-card-action btn-secondary" style="color:#10b981; padding:0.15rem 0.45rem; font-size:0.68rem;" data-inspector-action="verdict" data-task-code="' + escapeHtml(currentInspectorTask) + '" data-stage="' + escapeHtml(stage) + '" data-verdict="pass" title="Mark step passed">✓</button>');
                }
                if (policy.canFail) {
                    actionButtons.push('<button type="button" class="btn-card-action btn-secondary" style="color:#ef4444; padding:0.15rem 0.45rem; font-size:0.68rem;" data-inspector-action="verdict" data-task-code="' + escapeHtml(currentInspectorTask) + '" data-stage="' + escapeHtml(stage) + '" data-verdict="fail" title="Mark step failed / rollback">✕</button>');
                }
                if (policy.canRerun) {
                    actionButtons.push('<button type="button" class="btn-card-action btn-secondary" style="color:#f59e0b; padding:0.15rem 0.45rem; font-size:0.68rem;" data-inspector-action="rerun" data-task-code="' + escapeHtml(currentInspectorTask) + '" data-stage="' + escapeHtml(stage) + '" title="Rollback and rerun from this step">↺</button>');
                }
                const actionsCell = actionButtons.length > 0
                    ? '<div style="display:inline-flex; gap:0.25rem; align-items:center;">' + actionButtons.join('') + '</div>'
                    : '<span style="color:var(--text-dim); font-size:0.7rem;">-</span>';

                const agentFullLabel = formatInspectorAgentLabel(agentProvider, agentModel);
                let agentCellHtml = '<span style="color:var(--text-dim); font-size:0.72rem;">-</span>';
                if (agentProvider) {
                    const modelSub = (agentModel && agentModel.toLowerCase() !== agentProvider.toLowerCase())
                        ? (' <span class="step-agent-model">' + escapeHtml(agentModel) + '</span>')
                        : '';
                    agentCellHtml = '<span class="step-agent-badge" title="' + escapeHtml(agentFullLabel) + '">' + escapeHtml(agentProvider) + modelSub + '</span>';
                }

                return '<tr data-stage="' + escapeHtml(stage) + '">' +
                    '<td style="font-weight:600; white-space:nowrap;"><span style="color:var(--text-dim); font-size:0.7rem; margin-right:0.35rem;">' + (idx + 1) + '.</span>' + escapeHtml(stage) + '</td>' +
                    '<td><span class="step-status-pill" style="' + pillStyle + '">' + statusIcon + ' ' + escapeHtml(rawStatus) + '</span></td>' +
                    '<td style="white-space:nowrap;">' + agentCellHtml + '</td>' +
                    '<td style="font-family:ui-monospace,monospace; font-size:0.72rem; color:var(--text-dim); white-space:nowrap;">' + escapeHtml(formatIsoTimestamp(startedRaw)) + '</td>' +
                    '<td style="font-family:ui-monospace,monospace; font-size:0.72rem; color:var(--text-dim); white-space:nowrap;">' + escapeHtml(formatIsoTimestamp(finishedRaw)) + '</td>' +
                    '<td class="step-duration-cell" style="font-family:ui-monospace,monospace; font-size:0.72rem; color:var(--text-main); white-space:nowrap;">' + escapeHtml(durationText) + '</td>' +
                    '<td style="white-space:nowrap;">' + detailHtml + '</td>' +
                    '<td style="text-align:right; white-space:nowrap;">' + actionsCell + '</td>' +
                '</tr>';
            }).join('');

            container.innerHTML =
                '<div style="font-size:0.75rem; font-weight:700; text-transform:uppercase; letter-spacing:0.05em; color:var(--text-dim); margin-bottom:0.4rem;">Pipeline Steps (status.log)</div>' +
                '<div class="steps-table-wrap">' +
                    '<table class="steps-table">' +
                        '<thead>' +
                            '<tr>' +
                                '<th>Step</th>' +
                                '<th>Status</th>' +
                                '<th>Agent</th>' +
                                '<th>Started</th>' +
                                '<th>Finished</th>' +
                                '<th>Duration</th>' +
                                '<th>Verdict / Commit</th>' +
                                '<th style="text-align:right;">Actions</th>' +
                            '</tr>' +
                        '</thead>' +
                        '<tbody>' + rowsHtml + '</tbody>' +
                    '</table>' +
                '</div>';
        }

        function refreshInspector() {
            if (!currentInspectorTask) return;
            const code = currentInspectorTask;
            const sessionId = inspectorSessionId;
            inspectorRefreshSeq += 1;
            const refreshSeq = inspectorRefreshSeq;
            updateInspectorDeleteButtonState(code);
            updateInspectorStartDate(code);

            duskyFetch(taskApiUrl(code, '/artifacts'))
                .then(r => {
                    if (!r.ok) {
                        return r.json().then(b => {
                            throw new Error(b.error || 'Unable to load task files');
                        }).catch(e => {
                            throw (e instanceof Error ? e : new Error('Unable to load task files'));
                        });
                    }
                    return r.json();
                })
                .then(files => {
                    if (!isCurrentInspectorRefresh(sessionId, refreshSeq, code)) return;
                    currentInspectorArtifacts = Array.isArray(files) ? files : [];
                    liveInspectorPhaseUpdates = {};
                    renderInspectorStepsTable();
                    renderInspectorTabs();
                    const tabsNow = getInspectorPhaseEntries();
                    const activeTab = tabsNow[currentInspectorPhaseIndex];
                    const hasRealReqLog = Array.isArray(currentInspectorLogs)
                        && currentInspectorLogs.some(l => normalizeInspectorStageName(l && l.phase) === 'requirement');
                    const isSynthesizedReqActive = Boolean(
                        activeTab
                        && normalizeInspectorStageName(activeTab.phase) === 'requirement'
                        && !hasRealReqLog
                    );
                    if (
                        tabsNow.length > 0
                        && (isSynthesizedReqActive || (!document.getElementById('active-phase-preview') && !document.getElementById('active-terminal-text')))
                    ) {
                        selectInspectorPhase(Math.min(currentInspectorPhaseIndex, tabsNow.length - 1));
                    }
                    renderInspectorArtifactsList();
                })
                .catch(err => {
                    if (!isCurrentInspectorRefresh(sessionId, refreshSeq, code)) return;
                    currentInspectorArtifacts = [];
                    renderInspectorArtifactsList();
                    const artifactsEl = document.getElementById('inspector-artifacts');
                    if (artifactsEl) artifactsEl.textContent = err.message;
                });

            duskyFetch(taskApiUrl(code, '/analytics'))
                .then(r => r.ok ? r.json() : null)
                .then(analytics => {
                    if (!isCurrentInspectorRefresh(sessionId, refreshSeq, code)) return;
                    if (analytics) {
                        currentInspectorAnalytics = analytics;
                        const runsEl = document.getElementById('kpi-runs');
                        if (runsEl) runsEl.textContent = analytics.total_runs || 0;
                        const durEl = document.getElementById('kpi-duration');
                        if (durEl) durEl.textContent = formatDurationMs(analytics.total_duration_ms);
                        const phasesEl = document.getElementById('kpi-phases');
                        if (phasesEl) phasesEl.textContent = (analytics.phase_timings || []).length;
                        const statusEl = document.getElementById('kpi-status');
                        if (statusEl) statusEl.textContent = (analytics.latest_status || '-').toUpperCase();
                        renderInspectorStepsTable();
                    }
                })
                .catch(() => {
                    if (!isCurrentInspectorRefresh(sessionId, refreshSeq, code)) return;
                });

            duskyFetch(taskApiUrl(code, '/logs'))
                .then(r => {
                    if (!r.ok) {
                        return r.json().then(b => {
                            throw new Error(b.error || 'Unable to load execution logs');
                        }).catch(e => {
                            throw (e instanceof Error ? e : new Error('Unable to load execution logs'));
                        });
                    }
                    return r.json();
                })
                .then(logs => {
                    if (!isCurrentInspectorRefresh(sessionId, refreshSeq, code)) return;
                    currentInspectorLogs = Array.isArray(logs) ? logs : [];
                    currentInspectorPhaseIndex = 0;
                    renderInspectorStepsTable();
                    renderInspectorTabs();
                    const entries = getInspectorPhaseEntries();
                    if (entries.length > 0) {
                        selectInspectorPhase(0);
                    } else {
                        const contentEl = document.getElementById('inspector-phase-content');
                        if (contentEl) {
                            contentEl.innerHTML =
                                '<div class="empty-placeholder">No execution logs recorded yet for ' + escapeHtml(code) + '</div>';
                        }
                    }
                })
                .catch(err => {
                    if (!isCurrentInspectorRefresh(sessionId, refreshSeq, code)) return;
                    currentInspectorLogs = [];
                    currentInspectorPhaseIndex = 0;
                    renderInspectorTabs();
                    const contentEl = document.getElementById('inspector-phase-content');
                    if (contentEl) {
                        contentEl.innerHTML =
                            '<div class="empty-placeholder">Failed to load logs: ' + escapeHtml(err.message) + '</div>';
                    }
                });

            duskyFetch(taskApiUrl(code, '/chat-history'))
                .then(r => r.ok ? r.json() : [])
                .then(entries => {
                    if (!isCurrentInspectorRefresh(sessionId, refreshSeq, code)) return;
                    currentInspectorChatHistory = Array.isArray(entries) ? entries : [];
                    renderInspectorQuestionBanner(code);
                    renderInspectorChatHistoryTable();
                })
                .catch(() => {
                    if (!isCurrentInspectorRefresh(sessionId, refreshSeq, code)) return;
                    currentInspectorChatHistory = [];
                    renderInspectorQuestionBanner(code);
                });
        }

        function getInspectorPhaseEntries() {
            const rawLogs = Array.isArray(currentInspectorLogs) ? currentInspectorLogs.slice() : [];
            const hasRequirementLog = rawLogs.some(l => normalizeInspectorStageName(l && l.phase) === 'requirement');
            if (!hasRequirementLog) {
                const files = Array.isArray(currentInspectorArtifacts) ? currentInspectorArtifacts : [];
                const reqFile = files.find(f => {
                    const p = (f && f.path ? f.path : '').toLowerCase();
                    return p === 'requirement-spec.md' || p.endsWith('/requirement-spec.md');
                });
                const { rows } = computeInspectorStepRows();
                const reqRow = rows.find(r => r.stage === 'requirement');
                const hasLaterLogs = rawLogs.length > 0;
                if (reqFile || (reqRow && reqRow.rawStatus !== 'pending') || hasLaterLogs) {
                    const synthesized = {
                        phase: 'requirement',
                        status: (reqRow && reqRow.rawStatus) || (hasLaterLogs ? 'complete' : 'pending'),
                        verdict: (reqRow && reqRow.verdictVal) || (hasLaterLogs ? 'PASS' : ''),
                        started_at: (reqRow && reqRow.startedRaw) || null,
                        completed_at: (reqRow && reqRow.finishedRaw) || null,
                        duration_ms: null,
                        log_output: reqFile && typeof reqFile.content === 'string'
                            ? reqFile.content
                            : 'Requirement phase completed (no raw execution transcript recorded in the latest run).',
                    };
                    rawLogs.unshift(synthesized);
                }
            }
            const order = ['requirement', 'research', 'design', 'implement', 'verify', 'review', 'observation', 'git-commit'];
            return rawLogs.sort((a, b) => {
                const ia = order.indexOf(normalizeInspectorStageName(a && a.phase));
                const ib = order.indexOf(normalizeInspectorStageName(b && b.phase));
                return (ia === -1 ? 99 : ia) - (ib === -1 ? 99 : ib);
            });
        }

        function renderInspectorTabs() {
            const tabsContainer = document.getElementById('inspector-phase-tabs');
            const entries = getInspectorPhaseEntries();
            if (entries.length === 0) {
                tabsContainer.innerHTML = '';
                return;
            }

            tabsContainer.innerHTML = entries.map((log, idx) => {
                const verdict = (log.verdict || '').toUpperCase();
                let icon = '⚡';
                if (verdict === 'PASS' || normalizeStepStatus(log.status, log) === 'complete') icon = '✓';
                else if (verdict === 'FAIL') icon = '✕';
                const activeClass = (idx === currentInspectorPhaseIndex) ? ' active' : '';
                return `<button class="phase-tab${activeClass}" onclick="selectInspectorPhase(${idx})">
                    ${icon} ${escapeHtml(log.phase)}
                </button>`;
            }).join('');
        }

        function setInspectorPhaseViewMode(mode) {
            const isPreview = mode === 'preview';
            const previewEl = document.getElementById('active-phase-preview');
            const sourceEl = document.getElementById('active-terminal-text');
            const btnPreview = document.getElementById('phase-view-preview-btn');
            const btnSource = document.getElementById('phase-view-source-btn');
            if (previewEl) previewEl.hidden = !isPreview;
            if (sourceEl) sourceEl.hidden = isPreview;
            if (btnPreview) {
                btnPreview.setAttribute?.('aria-pressed', isPreview ? 'true' : 'false');
                btnPreview.style.background = isPreview ? 'var(--accent)' : '';
                btnPreview.style.color = isPreview ? 'var(--bg-base)' : '';
            }
            if (btnSource) {
                btnSource.setAttribute?.('aria-pressed', isPreview ? 'false' : 'true');
                btnSource.style.background = !isPreview ? 'var(--accent)' : '';
                btnSource.style.color = !isPreview ? 'var(--bg-base)' : '';
            }
        }

        function selectInspectorPhase(idx) {
            const entries = getInspectorPhaseEntries();
            currentInspectorPhaseIndex = idx;
            renderInspectorTabs();
            const log = entries[idx];
            if (!log) return;

            const verdict = (log.verdict || 'NONE').toUpperCase();
            const dur = formatDurationMs(log.duration_ms);
            const rawOutput = (log.log_output === null || log.log_output === undefined) ? 'No output recorded for this phase.' : (log.log_output === '' ? '(phase produced no output)' : log.log_output);
            currentInspectorRawOutput = rawOutput;

            const normPhase = normalizeInspectorStageName(log.phase);
            const { rows, lastNonPendingIdx } = computeInspectorStepRows();
            const stageRow = rows.find(r => r.stage === normPhase);
            const headerPolicy = getStageActionPolicy(stageRow, lastNonPendingIdx);
            const isCompletedPhase = normalizeStepStatus(log.status, log) === 'complete'
                || (stageRow && stageRow.rawStatus === 'complete');
            const defaultMode = isCompletedPhase ? 'preview' : 'source';
            const safeTask = escapeHtml(currentInspectorTask);
            const safePhase = escapeHtml(log.phase);
            let phaseActionBtns = '';
            if (headerPolicy.canPass) {
                phaseActionBtns += `<button type="button" class="btn-card-action btn-secondary" style="color:#10b981;" data-inspector-action="verdict" data-task-code="${safeTask}" data-stage="${safePhase}" data-verdict="pass" title="Approve stage gate">✓ Pass</button>`;
            }
            if (headerPolicy.canFail) {
                phaseActionBtns += `<button type="button" class="btn-card-action btn-secondary" style="color:#ef4444;" data-inspector-action="verdict" data-task-code="${safeTask}" data-stage="${safePhase}" data-verdict="fail" title="Reject stage gate">✕ Fail</button>`;
            }
            if (headerPolicy.canRerun) {
                phaseActionBtns += `<button type="button" class="btn-card-action btn-secondary" style="color:#f59e0b;" data-inspector-action="rerun" data-task-code="${safeTask}" data-stage="${safePhase}" title="Rollback and rerun from this stage">↺ Rerun</button>`;
            }

            const phaseAgentLabel = formatInspectorAgentLabel(
                log.provider || (stageRow && stageRow.agentProvider) || '',
                log.model || (stageRow && stageRow.agentModel) || ''
            );
            const phaseAgentBadgeHtml = phaseAgentLabel
                ? `<span class="step-agent-badge" title="Executed by ${escapeHtml(phaseAgentLabel)}">${escapeHtml(phaseAgentLabel)}</span>`
                : '';

            const container = document.getElementById('inspector-phase-content');
            container.innerHTML = `
                <div style="display:flex; justify-content:space-between; align-items:center; flex-wrap:wrap; gap:0.5rem; margin-bottom:0.75rem;">
                    <div>
                        <strong style="font-size:1rem; color:var(--text-main);">${escapeHtml(log.phase.toUpperCase())}</strong>
                        <span style="font-size:0.75rem; color:var(--text-dim); margin-left:0.5rem;" title="${escapeHtml(log.started_at || '')}">Started: ${escapeHtml(formatIsoTimestamp(log.started_at))}</span>
                    </div>
                    <div style="display:flex; gap:0.4rem; align-items:center; flex-wrap:wrap;">
                        ${phaseAgentBadgeHtml}
                        <span class="priority-badge" style="background:var(--bg-elevated); color:var(--text-dim);">${escapeHtml(dur)}</span>
                        <span class="priority-badge" style="background:${verdict === 'PASS' ? 'rgba(16,185,129,0.2)' : (verdict === 'FAIL' ? 'rgba(239,68,68,0.2)' : 'rgba(148,163,184,0.2)')}; color:${verdict === 'PASS' ? '#10b981' : (verdict === 'FAIL' ? '#ef4444' : '#94a3b8')};">
                            ${escapeHtml(verdict)}
                        </span>
                        <button type="button" id="phase-view-preview-btn" class="btn-card-action btn-secondary icon-action-btn" onclick="setInspectorPhaseViewMode('preview')" aria-pressed="${defaultMode === 'preview' ? 'true' : 'false'}" title="Preview rendered Markdown" aria-label="Preview"><svg class="ui-icon" style="width:14px;height:14px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"/><circle cx="12" cy="12" r="3"/></svg></button>
                        <button type="button" id="phase-view-source-btn" class="btn-card-action btn-secondary icon-action-btn" onclick="setInspectorPhaseViewMode('source')" aria-pressed="${defaultMode === 'source' ? 'true' : 'false'}" title="View raw source output" aria-label="Source"><svg class="ui-icon" style="width:14px;height:14px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/></svg></button>
                        ${phaseActionBtns}
                        <button type="button" class="btn-card-action btn-secondary icon-action-btn" onclick="copyTerminalOutput()" title="Copy phase output" aria-label="Copy"><svg class="ui-icon" style="width:14px;height:14px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="9" y="9" width="13" height="13" rx="2" ry="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg></button>
                    </div>
                </div>
                <div id="active-phase-preview" class="phase-markdown-preview markdown-body"${defaultMode === 'preview' ? '' : ' hidden'}></div>
                <pre class="terminal-block" id="active-terminal-text"${defaultMode === 'source' ? '' : ' hidden'}>${escapeHtml(rawOutput)}</pre>
            `;
            const previewEl = document.getElementById('active-phase-preview');
            if (previewEl) {
                renderMarkdown(previewEl, rawOutput);
            }
            setInspectorPhaseViewMode(defaultMode);
        }

        function updateVerdictActionHint() {
            const actionSelect = document.getElementById('verdict-action');
            const hintEl = document.getElementById('verdict-action-hint');
            const autoStartWrap = document.getElementById('verdict-autostart-wrap');
            if (!actionSelect || !hintEl) return;
            const val = actionSelect.value;
            const hints = {
                'promote': 'Marks review and git-commit complete in status.log and promotes the task card directly to the Completed column.',
                'advance_and_run': 'Marks this stage complete, advances the task milestone, and immediately resumes pipeline execution for the next stage.',
                'pass_only': 'Marks this stage complete and updates the task milestone without spawning a background runner.',
                'rollback_implement': 'Resets implement, verify, review, and git-commit to pending, saves your notes as top-priority instructions, and moves the task to Blocked (or restarts rework immediately).',
                'rollback_verify': 'Resets verify, review, and git-commit to pending, saves your notes as top-priority instructions, and moves the task to Blocked.',
                'rollback_review': 'Resets review and git-commit to pending, saves your notes as top-priority instructions, and moves the task to Blocked.',
                'fail_gate': 'Marks this stage gate as failed, resets any subsequent stages to pending, and moves the task card to the Blocked column.'
            };
            hintEl.textContent = hints[val] || '';
            if (autoStartWrap) {
                if (val.startsWith('rollback_') || val === 'fail_gate') {
                    autoStartWrap.style.display = 'flex';
                } else {
                    autoStartWrap.style.display = 'none';
                }
            }
        }

        function overrideVerdict(code, phase, verdict) {
            const normVerdict = (verdict || 'pass').toLowerCase();
            const normPhase = (phase || 'review').toLowerCase();
            const isPass = normVerdict === 'pass';
            document.getElementById('verdict-task-code').value = code;
            document.getElementById('verdict-phase').value = normPhase;
            document.getElementById('verdict-value').value = normVerdict;
            document.getElementById('verdict-display-task').textContent = code;
            document.getElementById('verdict-display-phase').textContent = normPhase;

            const badge = document.getElementById('verdict-modal-badge');
            const titleEl = document.getElementById('verdict-modal-title');
            const submitBtn = document.getElementById('verdict-submit-btn');
            const actionSelect = document.getElementById('verdict-action');
            const reasonLabel = document.getElementById('verdict-reason-label');
            const reasonInput = document.getElementById('verdict-reason');
            const autoStartCheck = document.getElementById('verdict-auto-start');
            if (autoStartCheck) autoStartCheck.checked = false;

            if (isPass) {
                badge.textContent = '✓ PASS';
                badge.style.background = 'rgba(16, 185, 129, 0.2)';
                badge.style.color = '#10b981';
                badge.style.border = '1px solid rgba(16, 185, 129, 0.45)';
                titleEl.textContent = normPhase === 'review' ? 'Approve Review & Promote' : 'Approve Stage Gate';
                submitBtn.textContent = normPhase === 'review' ? 'Approve & Promote' : 'Confirm Pass';
                submitBtn.style.background = '#10b981';
                submitBtn.style.borderColor = '#10b981';
                submitBtn.style.color = '#ffffff';
                if (reasonLabel) reasonLabel.textContent = 'Approval Notes (Optional)';
                reasonInput.value = 'Approved by operator';
                if (normPhase === 'review' || normPhase === 'git-commit' || normPhase === 'commit') {
                    actionSelect.innerHTML =
                        '<option value="promote">Promote to Completed (Complete Review &amp; Commit)</option>' +
                        '<option value="advance_and_run">Approve Review &amp; Run Commit Stage Now</option>' +
                        '<option value="pass_only">Mark Review Passed Only (Keep in Review)</option>';
                } else {
                    actionSelect.innerHTML =
                        '<option value="advance_and_run">Approve Gate &amp; Proceed to Next Phase</option>' +
                        '<option value="pass_only">Mark Gate Passed Only (Keep Paused)</option>' +
                        '<option value="promote">Promote Task Directly to Completed</option>';
                }
            } else {
                badge.textContent = '✕ FAIL';
                badge.style.background = 'rgba(239, 68, 68, 0.2)';
                badge.style.color = '#ef4444';
                badge.style.border = '1px solid rgba(239, 68, 68, 0.45)';
                titleEl.textContent = 'Reject Gate & Request Rework';
                submitBtn.textContent = 'Reject & Apply';
                submitBtn.style.background = '#ef4444';
                submitBtn.style.borderColor = '#ef4444';
                submitBtn.style.color = '#ffffff';
                if (reasonLabel) reasonLabel.textContent = 'Rework Instructions / Rejection Reason';
                reasonInput.value = 'Requires implementation rework';
                actionSelect.innerHTML =
                    '<option value="rollback_implement">Rollback to Implement &amp; Request Rework (Blocked)</option>' +
                    '<option value="rollback_verify">Rollback to Verify &amp; Request Re-verification</option>' +
                    '<option value="rollback_review">Rollback to Review &amp; Re-evaluate</option>' +
                    '<option value="fail_gate">Mark Current Stage Gate as Failed (Blocked)</option>';
            }

            updateVerdictActionHint();
            document.getElementById('verdict-modal').classList.add('open');
            setTimeout(() => {
                reasonInput.focus();
                reasonInput.select();
            }, 50);
        }

        function closeVerdictModal() {
            document.getElementById('verdict-modal').classList.remove('open');
        }

        function handleConfirmVerdict(e) {
            e.preventDefault();
            const code = document.getElementById('verdict-task-code').value;
            const phase = document.getElementById('verdict-phase').value;
            const verdict = document.getElementById('verdict-value').value;
            const reason = document.getElementById('verdict-reason').value;
            const action = document.getElementById('verdict-action').value;
            const autoStart = Boolean(document.getElementById('verdict-auto-start') && document.getElementById('verdict-auto-start').checked);
            closeVerdictModal();

            let rollbackTo = null;
            if (action === 'rollback_implement') rollbackTo = 'implement';
            else if (action === 'rollback_verify') rollbackTo = 'verify';
            else if (action === 'rollback_review') rollbackTo = 'review';

            duskyFetch(taskApiUrl(code, '/verdict'), {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({
                    phase: phase,
                    verdict: verdict,
                    reason: reason.trim() || null,
                    reviewer: 'operator',
                    action: action,
                    rollback_to: rollbackTo
                })
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                return r.json();
            })
            .then(res => {
                if (verdict === 'pass' && action === 'advance_and_run') {
                    showToast('Gate ' + phase.toUpperCase() + ' approved for ' + code + '. Proceeding to next phase...', false);
                    startTask(code);
                } else if (verdict === 'fail' && autoStart) {
                    showToast('Gate ' + phase.toUpperCase() + ' rejected for ' + code + '. Starting rework...', false);
                    startTask(code);
                } else {
                    showToast(res.message || ('Verdict ' + verdict.toUpperCase() + ' applied for ' + code), false);
                    refreshBoard();
                }
                if (currentInspectorTask === code) refreshInspector();
            })
            .catch(err => {
                showToast('Failed to record verdict: ' + err.message, true);
            });
        }

        function rerunStage(code, phase) {
            const normPhase = (phase || 'implement').toLowerCase();
            document.getElementById('rerun-task-code').value = code;
            document.getElementById('rerun-phase').value = normPhase;
            document.getElementById('rerun-display-task').textContent = code;
            document.getElementById('rerun-display-phase').textContent = normPhase;
            const reasonInput = document.getElementById('rerun-reason');
            reasonInput.value = 'Iterative refinement';
            const autoStartCheck = document.getElementById('rerun-auto-start');
            if (autoStartCheck) autoStartCheck.checked = true;
            document.getElementById('rerun-modal').classList.add('open');
            setTimeout(() => {
                reasonInput.focus();
                reasonInput.select();
            }, 50);
        }

        function closeRerunModal() {
            document.getElementById('rerun-modal').classList.remove('open');
        }

        function handleConfirmRerun(e) {
            e.preventDefault();
            const code = document.getElementById('rerun-task-code').value;
            const phase = document.getElementById('rerun-phase').value;
            const reason = document.getElementById('rerun-reason').value;
            const autoStart = Boolean(document.getElementById('rerun-auto-start') && document.getElementById('rerun-auto-start').checked);
            closeRerunModal();

            duskyFetch(taskApiUrl(code, '/rerun'), {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({
                    phase: phase,
                    reason: reason ? reason.trim() : null,
                    operator: 'operator'
                })
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                return r.json();
            })
            .then(res => {
                if (autoStart) {
                    showToast('Rolled back ' + code + ' to ' + phase.toUpperCase() + '. Starting execution...', false);
                    startTask(code);
                } else {
                    showToast('Stage ' + phase.toUpperCase() + ' rollback applied for ' + code, false);
                    refreshBoard();
                }
                if (currentInspectorTask === code) refreshInspector();
            })
            .catch(err => {
                showToast('Failed to rollback stage: ' + err.message, true);
            });
        }

        function promptTaskAnswer(code, repoId) {
            if (typeof repoId === 'string' && repoId.trim()) window.activeTaskRepoId = repoId.trim();
            duskyFetch(taskApiUrl(code, '/input'))
                .then(r => {
                    if (!r.ok) throw new Error('Failed to query task input status');
                    return r.json();
                })
                .then(info => {
                    const question = info.question || 'Agent is awaiting human decision or guidance.';
                    document.getElementById('answer-task-code').value = code;
                    const qidElem = document.getElementById('answer-question-id');
                    if (qidElem) qidElem.value = info.question_id || '';
                    document.getElementById('answer-display-task').textContent = code;
                    document.getElementById('answer-question-text').textContent = question;
                    const ansInput = document.getElementById('answer-input-text');
                    ansInput.value = '';
                    const promoteBox = document.getElementById('answer-promote-wwsd');
                    if (promoteBox) promoteBox.checked = false;
                    document.getElementById('answer-modal').classList.add('open');
                    setTimeout(() => ansInput.focus(), 50);
                })
                .catch(err => {
                    showToast('Error: ' + err.message, true);
                });
        }

        function closeAnswerModal() {
            const promoteBox = document.getElementById('answer-promote-wwsd');
            if (promoteBox) promoteBox.checked = false;
            document.getElementById('answer-modal').classList.remove('open');
        }

        function handleConfirmAnswer(e) {
            e.preventDefault();
            const code = document.getElementById('answer-task-code').value;
            const qidElem = document.getElementById('answer-question-id');
            const questionId = qidElem ? qidElem.value : null;
            const answer = document.getElementById('answer-input-text').value;
            const promoteBox = document.getElementById('answer-promote-wwsd');
            const promoteToWwsd = Boolean(promoteBox && promoteBox.checked);
            const questionText = document.getElementById('answer-question-text')?.textContent || '';
            if (!answer || !answer.trim()) return;
            closeAnswerModal();

            duskyFetch(taskApiUrl(code, '/input'), {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({
                    answer: answer.trim(),
                    question_id: questionId || undefined,
                    operator: 'operator',
                    promote_to_wwsd: false
                })
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                return r.json();
            })
            .then(res => {
                showToast('Answer delivered for ' + code + '. Pipeline resuming.', false);
                refreshBoard();
                if (currentInspectorTask === code) refreshInspector();
                if (promoteToWwsd) {
                    openWwsdPreviewModal({
                        taskCode: code,
                        question: questionText.trim() || undefined,
                        decision: answer.trim(),
                        entryKey: '',
                    });
                }
            })
            .catch(err => {
                showToast('Failed to deliver answer: ' + err.message, true);
            });
        }

        function escapeHtml(str) {
            if (str === null || str === undefined) return '';
            return String(str)
                .replace(/&/g, '&amp;')
                .replace(/</g, '&lt;')
                .replace(/>/g, '&gt;')
                .replace(/"/g, '&quot;')
                .replace(/'/g, '&#39;');
        }

        function safeTaskCode(code) {
            const norm = String(code ?? '').trim();
            return /^[A-Za-z0-9_-]+$/.test(norm) ? norm : null;
        }

        function resolveTaskStartStageTimestamps(taskObj, rawStatus) {
            const taskStartedAt = taskObj && taskObj.started_at ? taskObj.started_at : null;
            if (!taskStartedAt) {
                return { startedRaw: null, finishedRaw: null };
            }
            return {
                startedRaw: taskStartedAt,
                finishedRaw: rawStatus !== 'running' ? taskStartedAt : null,
            };
        }

        function buildCardActionBindings(safeCode, escapedCodeAttr, rawRepoId) {
            const trimmedRepoId = typeof rawRepoId === 'string' ? rawRepoId.trim() : '';
            const safeRepoArg = trimmedRepoId
                ? (', \'' + trimmedRepoId.replace(/[^A-Za-z0-9_-]/g, '') + '\'')
                : '';
            return {
                bindStartAction: safeCode
                    ? 'onclick="startTask(\'' + safeCode + '\'' + safeRepoArg + ')"'
                    : 'data-card-action="start" data-task-code="' + escapedCodeAttr + '"',
                bindAnswerAction: safeCode
                    ? 'onclick="promptTaskAnswer(\'' + safeCode + '\'' + safeRepoArg + ')"'
                    : 'data-card-action="answer" data-task-code="' + escapedCodeAttr + '"',
                bindInspectAction: safeCode
                    ? 'onclick="openLogInspector(\'' + safeCode + '\'' + safeRepoArg + ')"'
                    : 'data-card-action="inspect" data-task-code="' + escapedCodeAttr + '"',
                bindPauseGracefulAction: safeCode
                    ? 'onclick="pauseTask(\'' + safeCode + '\', \'graceful\'' + safeRepoArg + ')"'
                    : 'data-card-action="pause-graceful" data-task-code="' + escapedCodeAttr + '"',
            };
        }

        function restoreCardFocusIfLostToBody(cardId, controlId, board) {
            if (!cardId || document.activeElement !== document.body) return;
            const card = document.getElementById(cardId);
            const controls = card
                ? Array.from(card.querySelectorAll('[data-card-control]:not(:disabled)'))
                    .filter(control => control.getClientRects().length > 0)
                : [];
            const target = controls.find(control => control.dataset.cardControl === controlId)
                || controls.find(control => control.dataset.cardControl === 'inspect')
                || controls[0]
                || board;
            target.focus({ preventScroll: true });
        }

        function resolveTaskDisplayTitle(code, fallbackTitle) {
            const tasks = Array.isArray(window.lastLoadedTasks) ? window.lastLoadedTasks : [];
            const found = tasks.find(t => String(t.code ?? '') === String(code ?? ''));
            if (found) {
                return String(found.title || found.slug || found.code || '');
            }
            return String(fallbackTitle || code || '');
        }

        function handleBoardDelegatedClick(e) {
            const target = e && e.target;
            if (!target || typeof target.closest !== 'function') return;

            const providerBtn = target.closest('[data-card-action="set-provider"]');
            if (providerBtn) {
                setTaskCli(
                    providerBtn.getAttribute('data-task-code') || '',
                    providerBtn.getAttribute('data-provider-id') || '',
                    e
                );
                return;
            }

            const pickerBtn = target.closest('[data-card-action="toggle-agent-menu"]');
            if (pickerBtn) {
                toggleAgentMenu(pickerBtn.getAttribute('data-task-code') || '', e);
                return;
            }

            if (target.closest('.agent-picker-menu')) {
                e.stopPropagation();
                return;
            }

            const depPill = target.closest('[data-card-action="scroll-dependency"]');
            if (depPill) {
                scrollToTask(depPill.getAttribute('data-dep-code') || '', e);
                return;
            }

            const clickedCard = target.closest('.task-card');
            window.activeTaskRepoId = clickedCard ? (clickedCard.getAttribute('data-repo-id') || null) : null;
            const actionBtn = target.closest('[data-card-action]');
            if (actionBtn) {
                const code = actionBtn.getAttribute('data-task-code') || '';
                const action = actionBtn.getAttribute('data-card-action');
                if (action === 'delete') {
                    const title = resolveTaskDisplayTitle(code, actionBtn.getAttribute('data-task-title'));
                    openDeleteTaskModal(code, title);
                } else if (action === 'cancel-queue') {
                    pauseTask(code, 'immediate');
                } else if (action === 'retry') {
                    retryTask(code, actionBtn.getAttribute('data-gate') || 'verify', window.activeTaskRepoId);
                } else if (action === 'override-verdict') {
                    overrideVerdict(
                        code,
                        actionBtn.getAttribute('data-gate') || 'verify',
                        actionBtn.getAttribute('data-verdict') || 'pass'
                    );
                } else if (action === 'pause-graceful') {
                    pauseTask(code, 'graceful');
                } else if (action === 'pause-immediate') {
                    pauseTask(code, 'immediate');
                } else if (action === 'start') {
                    startTask(code);
                } else if (action === 'archive') {
                    toggleTaskArchive(code, true);
                } else if (action === 'unarchive') {
                    toggleTaskArchive(code, false);
                } else if (action === 'commentary') {
                    const cardRepo = clickedCard ? clickedCard.getAttribute('data-repo-id') : null;
                    openCommentaryModal(code, cardRepo);
                } else if (action === 'inspect') {
                    openLogInspector(code);
                } else if (action === 'finops') {
                    if (e && typeof e.stopPropagation === 'function') e.stopPropagation();
                    openFinOpsModal(code);
                } else if (action === 'answer') {
                    promptTaskAnswer(code);
                }
                return;
            }

            const card = target.closest('.task-card[data-task-code]');
            if (card) {
                handleCardClick(card.getAttribute('data-task-code') || '', e);
            }
        }

        const taskBoardElement = document.getElementById('task-board');
        if (taskBoardElement && typeof taskBoardElement.addEventListener === 'function') {
            taskBoardElement.addEventListener('click', handleBoardDelegatedClick);
        }
        const attentionTrackEl = document.getElementById('attention-drawer-track');
        if (attentionTrackEl && typeof attentionTrackEl.addEventListener === 'function') {
            attentionTrackEl.addEventListener('click', handleBoardDelegatedClick);
        }

        function copyTerminalOutput() {
            const el = document.getElementById('active-terminal-text');
            const text = currentInspectorRawOutput || (el ? el.textContent : '');
            if (!text && !el) return;
            navigator.clipboard.writeText(text)
                .then(() => showToast('Log copied to clipboard', false))
                .catch(() => showToast('Failed to copy', true));
        }

        window.availableProviders = [];
        window.currentDefaultProvider = 'gemini';
        window.openAgentMenuTaskCode = null;

        function toggleAgentMenu(code, e) {
            if (e) e.stopPropagation();
            const norm = (code || '').toUpperCase().trim();
            if (window.openAgentMenuTaskCode === norm) {
                window.openAgentMenuTaskCode = null;
            } else {
                window.openAgentMenuTaskCode = norm;
            }
            document.querySelectorAll('.agent-picker-menu').forEach(menu => {
                if (menu.getAttribute('data-task') === window.openAgentMenuTaskCode) {
                    menu.classList.add('open');
                } else {
                    menu.classList.remove('open');
                }
            });
        }

        document.addEventListener('click', () => {
            if (window.openAgentMenuTaskCode) {
                window.openAgentMenuTaskCode = null;
                document.querySelectorAll('.agent-picker-menu.open').forEach(menu => {
                    menu.classList.remove('open');
                });
            }
        });

        function isDepSatisfied(depCode, allTasks, parentTask) {
            const norm = (depCode || '').trim().toUpperCase();
            if (!norm) return true;
            if (parentTask && typeof parentTask.queued === 'boolean') {
                const unresolved = Array.isArray(parentTask.unresolved_prerequisites)
                    ? parentTask.unresolved_prerequisites
                    : [];
                return !unresolved.some(u => String(u || '').trim().toUpperCase() === norm);
            }
            const found = allTasks.find(t => (t.code || '').toUpperCase() === norm);
            if (!found) return false;
            if (found.archived) return true;
            const st = (found.stage || found.status || '').toUpperCase().trim();
            const raw = (found.status || '').toUpperCase().trim();
            return ['TASK_COMPLETED', 'COMPLETED', 'CLOSED', 'REVIEW_DONE', 'OBSERVATION_DONE'].includes(st)
                || ['TASK_COMPLETED', 'COMPLETED', 'CLOSED', 'REVIEW_DONE', 'OBSERVATION_DONE'].includes(raw);
        }

        function getTaskUnresolvedDeps(task, allTasks) {
            if (!task) return [];
            if (typeof task.queued === 'boolean') {
                return Array.isArray(task.unresolved_prerequisites) ? task.unresolved_prerequisites : [];
            }
            const deps = Array.isArray(task.blocked_by) ? task.blocked_by : [];
            return deps.filter(d => !isDepSatisfied(d, allTasks));
        }

        function scrollToTask(code, e) {
            if (e) e.preventDefault();
            const safeUpper = safeTaskCode(code)?.toUpperCase();
            const el = safeUpper ? document.getElementById('task-card-' + safeUpper) : null;
            if (el) {
                el.scrollIntoView({ behavior: 'smooth', block: 'center' });
                el.style.borderColor = 'var(--accent)';
                el.style.boxShadow = '0 0 15px var(--accent-glow)';
                setTimeout(() => {
                    el.style.borderColor = '';
                    el.style.boxShadow = '';
                }, 2000);
            } else {
                showToast('Target task ' + String(code ?? '') + ' not found on board', true);
            }
        }

        function setTaskCli(code, provider, e) {
            if (e) e.stopPropagation();
            window.openAgentMenuTaskCode = null;
            duskyFetch(taskApiUrl(code, '/provider'), {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ provider: provider || null })
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                return r.json();
            })
            .then(res => {
                showToast('Task ' + code + ' agent set to ' + res.effective_provider, false);
                refreshBoard();
            })
            .catch(err => {
                showToast('Failed to update agent for ' + code + ': ' + err.message, true);
                refreshBoard();
            });
        }

        function isWorkflowCompleted(t) {
            const st = (t.stage || t.status || 'TASK_CREATED').toUpperCase().trim();
            const rawStatus = (t.status || 'TASK_CREATED').toUpperCase().trim();
            return st === 'COMPLETED' || st === 'TASK_COMPLETED' || st === 'DONE'
                || rawStatus === 'COMPLETED' || rawStatus === 'TASK_COMPLETED' || rawStatus === 'CLOSED';
        }

        function getTaskLane(t, allTasks) {
            const st = (t.stage || t.status || 'TASK_CREATED').toUpperCase().trim();
            const rawStatus = (t.status || 'TASK_CREATED').toUpperCase().trim();
            if (t.queued) return 'TODO';
            const unsatisfiedDeps = getTaskUnresolvedDeps(t, allTasks);
            const isFailedStatus = ['BLOCKED', 'FAILED', 'TIMED_OUT', 'VERIFY_FAIL', 'QUALITY_GATE_FAIL'].includes(rawStatus)
                || ['BLOCKED', 'FAILED', 'TIMED_OUT'].includes(st);
            const isAttnRequired = t.userInput === 'REQUIRED';

            if (isWorkflowCompleted(t)) {
                return 'COMPLETED';
            }
            if ((isFailedStatus || isAttnRequired) && !(!t.paused && t.pid)) {
                return 'BLOCKED';
            }
            if (st === 'REVIEW' || st === 'REVIEW_DONE' || st === 'IN_REVIEW' || rawStatus === 'REVIEW_DONE' || rawStatus === 'OBSERVATION_DONE' || rawStatus === 'QUALITY_GATE_PASS') {
                return 'REVIEW';
            }
            if (st === 'IN_PROGRESS' || st === 'TASK_STARTED' || st === 'RUNNING' || (!t.paused && t.pid)) {
                return 'IN_PROGRESS';
            }
            return 'TODO';
        }

        function boardTaskPriority(task) {
            return (task.priority || '').trim().toUpperCase() || 'HIGH';
        }

        function boardTaskStatus(task) {
            return String(task.status || 'TASK_CREATED').toUpperCase().trim() || 'TASK_CREATED';
        }

        function formatWorkflowStatusLabel(status) {
            return String(status || 'TASK_CREATED').replace(/_/g, ' ');
        }

        const BOARD_PRIORITY_OPTIONS = [
            { value: '', label: 'All priorities' },
            { value: 'HIGH', label: 'High' },
            { value: 'MEDIUM', label: 'Medium' },
            { value: 'LOW', label: 'Low' },
        ];

        const SESSION_MODE_OPTIONS = [
            { value: 'build', label: 'Build — reuse req/design/implement; fresh gates (Default)' },
            { value: 'plan-build', label: 'Plan + Build — 2 sessions (plan vs implement); fresh gates' },
            { value: 'isolated', label: 'Isolated — fresh stateless session for every stage' },
            { value: 'single', label: 'Single — one shared session across all stages' },
        ];

        const DUSKY_SELECT_META = {
            'board-priority-filter': {
                wrapperId: 'board-priority-dropdown',
                triggerId: 'board-priority-trigger',
                labelId: 'board-priority-label',
                menuId: 'board-priority-menu',
            },
            'board-status-filter': {
                wrapperId: 'board-status-dropdown',
                triggerId: 'board-status-trigger',
                labelId: 'board-status-label',
                menuId: 'board-status-menu',
            },
            'setting-theme': {
                wrapperId: 'setting-theme-dropdown',
                triggerId: 'setting-theme-trigger',
                labelId: 'setting-theme-label',
                menuId: 'setting-theme-menu',
            },
            'setting-provider': {
                wrapperId: 'setting-provider-dropdown',
                triggerId: 'setting-provider-trigger',
                labelId: 'setting-provider-label',
                menuId: 'setting-provider-menu',
            },
            'setting-session-mode': {
                wrapperId: 'setting-session-mode-dropdown',
                triggerId: 'setting-session-mode-trigger',
                labelId: 'setting-session-mode-label',
                menuId: 'setting-session-mode-menu',
            },
            'setting-observation-mode': {
                wrapperId: 'setting-observation-mode-dropdown',
                triggerId: 'setting-observation-mode-trigger',
                labelId: 'setting-observation-mode-label',
                menuId: 'setting-observation-mode-menu',
            },
            'task-repo': {
                wrapperId: 'task-repo-dropdown',
                triggerId: 'task-repo-trigger',
                labelId: 'task-repo-label',
                menuId: 'task-repo-menu',
            },
            'artifact-sort-order': {
                wrapperId: 'artifact-sort-order-dropdown',
                triggerId: 'artifact-sort-order-trigger',
                labelId: 'artifact-sort-order-label',
                menuId: 'artifact-sort-order-menu',
            },
        };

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

        let settingsLoadedOnce = false;
        let settingsLoadSeq = 0;
        let lastSavedTheme = 'light';

        function setSettingsSaveEnabled(enabled) {
            const modalEl = document.getElementById('settings-modal');
            if (!modalEl || typeof modalEl.querySelector !== 'function') return;
            const saveBtn = modalEl.querySelector('button[type="submit"]');
            if (saveBtn) saveBtn.disabled = !enabled;
        }

        function openSettingsModal() {
            const modalEl = document.getElementById('settings-modal');
            if (modalEl) modalEl.classList.add('open');
            setSettingsSaveEnabled(false);
            loadSettings(true);
        }

        function closeSettingsModal() {
            const modalEl = document.getElementById('settings-modal');
            if (modalEl) modalEl.classList.remove('open');
            applyTheme(lastSavedTheme);
        }

        function previewTheme(theme) {
            applyTheme(theme);
        }

        function applyTheme(theme) {
            if (theme === 'light') {
                document.documentElement.setAttribute('data-theme', 'light');
            } else {
                document.documentElement.removeAttribute('data-theme');
            }
        }

        function renderSlotsList(slots, maxParallelism) {
            const c = document.getElementById('slots-list-container');
            if (!c) return;
            const occupied = Array.isArray(slots) ? slots : [];
            c.innerHTML = Array.from({length: maxParallelism}, (_, index) => {
                const slot = occupied.find(s => s.slot_index === index);
                return '<div style="display:flex; justify-content:space-between; padding:0.25rem 0; border-bottom:1px solid var(--border);">' +
                    '<span><strong>Slot #' + index + ':</strong> ' + (slot ? escapeHtml(slot.task_code) : 'Empty') + '</span>' +
                    '<span>' + (slot ? 'PID ' + slot.pid : 'Available') + '</span></div>';
            }).join('');
        }

        function loadSettings(populateForm) {
            const seq = ++settingsLoadSeq;
            duskyFetch('/api/settings')
                .then(r => {
                    if (!r.ok) throw new Error('Failed to load settings (HTTP ' + r.status + ')');
                    return r.json();
                })
                .then(data => {
                    if (seq !== settingsLoadSeq) return;
                    settingsLoadedOnce = true;
                    lastSavedTheme = data.theme || 'light';
                    window.availableProviders = Array.isArray(data.available_providers) ? data.available_providers : [];
                    window.currentDefaultProvider = data.provider || 'gemini';

                    const capacityInput = document.getElementById('setting-parallelism');
                    if (capacityInput) capacityInput.min = Math.max(1, ...(data.slots || []).map(s => s.slot_index + 1));
                    const modalEl = document.getElementById('settings-modal');
                    const modalOpen = modalEl && modalEl.classList.contains('open');
                    if (!modalOpen || populateForm) {
                        applyTheme(data.theme);
                        const sel = document.getElementById('setting-theme');
                        if (sel) sel.value = data.theme;
                        syncDuskySelectUi('setting-theme', THEME_OPTIONS);
                        const par = document.getElementById('setting-parallelism');
                        if (par) par.value = data.parallelism;
                        const prov = document.getElementById('setting-provider');
                        if (prov && Array.isArray(data.available_providers)) {
                            const provOpts = data.available_providers.map(p => ({
                                value: p.id,
                                label: p.name + (p.accessible ? ' (installed)' : ' (not installed)'),
                                disabled: !p.accessible,
                            }));
                            prov.innerHTML = data.available_providers.map(p => {
                                const disabledAttr = p.accessible ? '' : 'disabled';
                                const suffix = p.accessible ? ' (installed)' : ' (not installed)';
                                return '<option value="' + escapeHtml(p.id) + '" ' + disabledAttr + '>' +
                                    escapeHtml(p.name) + suffix +
                                    '</option>';
                            }).join('');
                            prov.value = data.provider;
                            syncDuskySelectUi('setting-provider', provOpts);
                        } else {
                            syncDuskySelectUi('setting-provider', DEFAULT_PROVIDER_OPTIONS);
                        }

                        const settingsProviders = (Array.isArray(data.available_providers) && data.available_providers.length > 0)
                            ? data.available_providers
                            : DEFAULT_PROVIDER_OPTIONS.map(o => ({ id: o.value, name: o.label }));

                        const psContainer = document.getElementById('provider-settings-container');
                        if (psContainer) {
                            psContainer.innerHTML = settingsProviders.map(p => {
                                const val = (data.provider_settings && data.provider_settings[p.id]) || '';
                                return '<div style="display:flex; align-items:center; gap:0.5rem;">' +
                                    '<span style="min-width:115px; font-size:0.75rem; font-weight:600; color:var(--text-dim);">' + escapeHtml(p.name) + ':</span>' +
                                    '<input type="text" class="provider-setting-input" data-provider="' + escapeHtml(p.id) + '" value="' + escapeHtml(val) + '" placeholder="Optional settings JSON path (e.g. ./settings/' + escapeHtml(p.id) + '.json)" style="flex:1; padding:0.35rem 0.6rem; font-size:0.78rem;" />' +
                                '</div>';
                            }).join('');
                        }

                        const paContainer = document.getElementById('provider-args-container');
                        if (paContainer) {
                            paContainer.innerHTML = settingsProviders.map(p => {
                                const val = (data.provider_args && data.provider_args[p.id]) || '';
                                return '<div style="display:flex; align-items:center; gap:0.5rem;">' +
                                    '<span style="min-width:115px; font-size:0.75rem; font-weight:600; color:var(--text-dim);">' + escapeHtml(p.name) + ':</span>' +
                                    '<input type="text" class="provider-arg-input" data-provider="' + escapeHtml(p.id) + '" value="' + escapeHtml(val) + '" placeholder="Optional extra CLI flags (e.g. --effort high)" style="flex:1; padding:0.35rem 0.6rem; font-size:0.78rem; font-family:ui-monospace, SFMono-Regular, Menlo, monospace;" />' +
                                '</div>';
                            }).join('');
                        }

                        const errBanner = document.getElementById('settings-error-banner');
                        if (errBanner) {
                            if (errBanner.style) errBanner.style.display = 'none';
                            errBanner.textContent = '';
                        }

                        const archInput = document.getElementById('setting-archive-days');
                        if (archInput && data.archive_days) archInput.value = data.archive_days;
                        const autoArchInput = document.getElementById('setting-auto-archive');
                        if (autoArchInput) autoArchInput.checked = data.auto_archive !== false;
                        const wtCleanupDaysInput = document.getElementById('setting-worktree-cleanup-days');
                        if (wtCleanupDaysInput && data.worktree_cleanup_days) wtCleanupDaysInput.value = data.worktree_cleanup_days;
                        const autoWtCleanupInput = document.getElementById('setting-auto-cleanup-worktrees');
                        if (autoWtCleanupInput) autoWtCleanupInput.checked = data.auto_cleanup_worktrees !== false;
                        const sessionModeSel = document.getElementById('setting-session-mode');
                        if (sessionModeSel && data.session_mode) sessionModeSel.value = data.session_mode;
                        syncDuskySelectUi('setting-session-mode', SESSION_MODE_OPTIONS);
                        const obsModeSel = document.getElementById('setting-observation-mode');
                        if (obsModeSel && data.observation_mode) obsModeSel.value = data.observation_mode;
                        syncDuskySelectUi('setting-observation-mode', OBSERVATION_MODE_OPTIONS);
                        const autoDecomposeEl = document.getElementById('setting-auto-decompose');
                        if (autoDecomposeEl) autoDecomposeEl.checked = data.auto_decompose !== false;
                        window.autoQueueDependencies = Boolean(data.auto_queue_dependencies);
                        const autoQueueDepsEl = document.getElementById('setting-auto-queue-dependencies');
                        if (autoQueueDepsEl) autoQueueDepsEl.checked = Boolean(data.auto_queue_dependencies);
                        applyQuotaPauseSettings(data.quota_pause);
                        const mcpAllPhasesEl = document.getElementById('setting-mcp-all-phases');
                        if (mcpAllPhasesEl) mcpAllPhasesEl.checked = Boolean(data.mcp_all_phases);
                        setSettingsSaveEnabled(true);
                    }
                    const summary = document.getElementById('slots-summary');
                    if (summary) summary.textContent = data.active_slots + '/' + data.parallelism;
                    renderSlotsList(data.slots, data.parallelism);

                    duskyFetch('/api/bin')
                        .then(r => r.json())
                        .then(items => {
                            const el = document.getElementById('bin-count');
                            if (el) el.textContent = Array.isArray(items) ? items.length : 0;
                        })
                        .catch(() => {});
                })
                .catch(err => {
                    if (seq !== settingsLoadSeq) return;
                    if (populateForm) {
                        setSettingsSaveEnabled(settingsLoadedOnce);
                        const errBanner = document.getElementById('settings-error-banner');
                        if (errBanner) {
                            errBanner.textContent = (err && err.message) ? err.message : 'Failed to load settings';
                            if (errBanner.style) errBanner.style.display = 'block';
                        }
                    }
                });
        }

        function handleSaveSettings(e) {
            e.preventDefault();
            const errBanner = document.getElementById('settings-error-banner');
            if (!settingsLoadedOnce) {
                const msg = 'Settings have not finished loading yet. Please wait and retry.';
                if (errBanner) {
                    errBanner.textContent = msg;
                    if (errBanner.style) errBanner.style.display = 'block';
                }
                showToast(msg, true);
                return;
            }
            if (errBanner) {
                if (errBanner.style) errBanner.style.display = 'none';
                errBanner.textContent = '';
            }
            const theme = document.getElementById('setting-theme').value;
            const parallelism = parseInt(document.getElementById('setting-parallelism').value, 10);
            const provider = document.getElementById('setting-provider').value;
            const archive_days = parseInt(document.getElementById('setting-archive-days').value, 10) || 3;
            const auto_archive = document.getElementById('setting-auto-archive').checked;
            const worktree_cleanup_days = parseInt(document.getElementById('setting-worktree-cleanup-days').value, 10) || 3;
            const auto_cleanup_worktrees = document.getElementById('setting-auto-cleanup-worktrees').checked;
            const sessionModeEl = document.getElementById('setting-session-mode');
            const session_mode = sessionModeEl ? sessionModeEl.value : 'build';
            const autoDecomposeInput = document.getElementById('setting-auto-decompose');
            const auto_decompose = autoDecomposeInput ? Boolean(autoDecomposeInput.checked) : true;
            const autoQueueDepsInput = document.getElementById('setting-auto-queue-dependencies');
            const auto_queue_dependencies = autoQueueDepsInput ? Boolean(autoQueueDepsInput.checked) : false;
            window.autoQueueDependencies = auto_queue_dependencies;
            const quota_pause = collectQuotaPauseSettings();
            const mcpAllPhasesInput = document.getElementById('setting-mcp-all-phases');
            const mcp_all_phases = mcpAllPhasesInput ? Boolean(mcpAllPhasesInput.checked) : false;
            const obsModeEl = document.getElementById('setting-observation-mode');
            const observation_mode = obsModeEl ? obsModeEl.value : 'off';

            const provider_settings = {};
            document.querySelectorAll('.provider-setting-input').forEach(inp => {
                const prov = inp.getAttribute('data-provider');
                const val = inp.value.trim();
                if (prov && val) {
                    provider_settings[prov] = val;
                }
            });

            const provider_args = {};
            document.querySelectorAll('.provider-arg-input').forEach(inp => {
                const prov = inp.getAttribute('data-provider');
                const val = inp.value.trim();
                if (prov && val) {
                    provider_args[prov] = val;
                }
            });

            duskyFetch('/api/settings', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ theme, parallelism, provider, provider_settings, provider_args, archive_days, auto_archive, auto_cleanup_worktrees, worktree_cleanup_days, session_mode, mcp_all_phases, observation_mode, auto_decompose, auto_queue_dependencies, quota_pause })
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                return r.json();
            })
            .then(data => {
                lastSavedTheme = data.theme || theme || 'light';
                applyTheme(lastSavedTheme);
                window.currentDefaultProvider = data.provider || 'gemini';
                const summary = document.getElementById('slots-summary');
                if (summary) summary.textContent = data.active_slots + '/' + data.parallelism;
                document.getElementById('settings-modal').classList.remove('open');
                showToast('Settings saved successfully (Provider: ' + data.provider + ')', false);
                refreshBoard();
            })
            .catch(err => {
                if (errBanner) {
                    errBanner.textContent = err.message;
                    if (errBanner.style) errBanner.style.display = 'block';
                }
                showToast('Failed to save settings: ' + err.message, true);
            });
        }

        let pendingDeleteTaskCode = null;

        function openDeleteTaskModal(code, title) {
            if (isTaskCodeInProgress(code)) {
                showToast('Cannot delete task ' + code + ' while it is in progress', true);
                return;
            }
            pendingDeleteTaskCode = code;
            document.getElementById('delete-task-code').textContent = code;
            document.getElementById('delete-task-title').textContent = title || code;
            document.getElementById('delete-task-modal').classList.add('open');
        }

        function closeDeleteTaskModal() {
            pendingDeleteTaskCode = null;
            document.getElementById('delete-task-modal').classList.remove('open');
        }

        function confirmDeleteTask() {
            if (!pendingDeleteTaskCode) return;
            const code = pendingDeleteTaskCode;
            duskyFetch(taskApiUrl(code, '/delete'), {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' }
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                return r.json();
            })
            .then(res => {
                closeDeleteTaskModal();
                closeLogInspector();
                showToast('Task ' + code + ' moved to recycle bin (7-day retention)', false);
                refreshBoard();
            })
            .catch(err => {
                showToast('Failed to delete task ' + code + ': ' + err.message, true);
            });
        }

        function toggleTaskArchive(code, archived) {
            const endpoint = taskApiUrl(code, archived ? '/archive' : '/unarchive');
            duskyFetch(endpoint, {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' }
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                return r.json();
            })
            .then(res => {
                showToast((archived ? 'Archived' : 'Unarchived') + ' task ' + code, false);
                refreshBoard();
            })
            .catch(err => {
                showToast('Archive error: ' + err.message, true);
            });
        }

        function archiveCompletedNow() {
            duskyFetch('/api/tasks/archive-completed', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' }
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                return r.json();
            })
            .then(data => {
                showToast('Archived ' + (data.archived_count || 0) + ' completed tasks', false);
                refreshBoard();
                closeSettingsModal();
            })
            .catch(err => {
                showToast('Archive completed failed: ' + err.message, true);
            });
        }

        function toggleShowArchived(checked) {
            window.showArchived = checked;
            refreshBoard();
        }

        function openBinModal() {
            document.getElementById('bin-modal').classList.add('open');
            loadBinItems();
        }

        function closeBinModal() {
            document.getElementById('bin-modal').classList.remove('open');
        }

        function loadBinItems() {
            const container = document.getElementById('bin-items-container');
            container.innerHTML = '<div class="empty-placeholder">Loading bin items...</div>';
            duskyFetch('/api/bin')
                .then(r => {
                    if (!r.ok) throw new Error('Failed to fetch bin');
                    return r.json();
                })
                .then(items => {
                    window.lastBinTasks = Array.isArray(items) ? items : [];
                    const binBadge = document.getElementById('bin-count');
                    if (binBadge) binBadge.textContent = window.lastBinTasks.length;

                    if (window.lastBinTasks.length === 0) {
                        container.innerHTML = '<div class="empty-placeholder">Recycle bin is empty</div>';
                        return;
                    }

                    container.innerHTML = window.lastBinTasks.map(t => {
                        const delDate = t.deleted_at ? t.deleted_at.substring(0, 16).replace('T', ' ') : 'Recently';
                        return '<div class="task-card" style="margin-bottom:0.35rem;">' +
                            '<div class="card-header">' +
                                '<span class="card-code">' + escapeHtml(t.code) + '</span>' +
                                '<span style="font-size:0.75rem; color:var(--text-dim);">Deleted: ' + escapeHtml(delDate) + '</span>' +
                            '</div>' +
                            '<div class="card-title">' + escapeHtml(t.title || t.slug) + '</div>' +
                            '<div class="card-footer" style="margin-top:0.4rem; justify-content:space-between;">' +
                                '<span style="font-size:0.75rem; color:#f87171;">Purges 7 days after deletion</span>' +
                                '<div class="card-actions">' +
                                    '<button type="button" class="btn-card-action btn-secondary" data-view-code="' + escapeHtml(t.code) + '">View details</button>' +
                                    '<button type="button" class="btn-card-action" style="background:#10b981; color:#fff;" data-restore-code="' + escapeHtml(t.code) + '">↺ Restore</button>' +
                                '</div>' +
                            '</div>' +
                        '</div>';
                    }).join('');
                })
                .catch(err => {
                    container.innerHTML = '<div class="empty-placeholder">Error loading bin: ' + escapeHtml(err.message) + '</div>';
                });
        }

        function restoreTask(code) {
            duskyFetch(taskApiUrl(code, '/restore'), {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' }
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                return r.json();
            })
            .then(res => {
                showToast('Restored task ' + code + ' from recycle bin', false);
                loadBinItems();
                refreshBoard();
            })
            .catch(err => {
                showToast('Failed to restore task: ' + err.message, true);
            });
        }

        function emptyBinNow() {
            const btn = document.getElementById('empty-bin-btn');
            if (btn && btn.getAttribute('data-confirm') !== 'true') {
                btn.setAttribute('data-confirm', 'true');
                btn.textContent = 'Confirm Permanent Purge';
                btn.style.background = '#dc2626';
                btn.style.color = '#ffffff';
                setTimeout(() => {
                    if (btn.getAttribute('data-confirm') === 'true') {
                        btn.removeAttribute('data-confirm');
                        btn.textContent = 'Empty Bin';
                        btn.style.background = '';
                        btn.style.color = '#ef4444';
                    }
                }, 4000);
                return;
            }
            if (btn) {
                btn.removeAttribute('data-confirm');
                btn.textContent = 'Empty Bin';
                btn.style.background = '';
                btn.style.color = '#ef4444';
            }
            duskyFetch('/api/bin/empty', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' }
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                return r.json();
            })
            .then(res => {
                showToast('Recycle bin emptied', false);
                loadBinItems();
                refreshBoard();
            })
            .catch(err => {
                showToast('Failed to empty bin: ' + err.message, true);
            });
        }

        let currentFinOpsScope = 'project';
        let currentFinOpsProjectRoot = null;
        let currentFinOpsProjectName = null;
        let currentFinOpsTaskCode = null;
        let finopsRequestSeq = 0;

        function syncFinOpsScopeButtons() {
            const projBtn = document.getElementById('finops-scope-project');
            const globBtn = document.getElementById('finops-scope-global');
            const isGlobal = currentFinOpsScope === 'global';
            if (projBtn) {
                projBtn.classList.toggle('active', !isGlobal);
                projBtn.setAttribute('aria-selected', String(!isGlobal));
            }
            if (globBtn) {
                globBtn.classList.toggle('active', isGlobal);
                globBtn.setAttribute('aria-selected', String(isGlobal));
            }
        }

        function setFinOpsScope(scope) {
            currentFinOpsScope = (scope === 'global') ? 'global' : 'project';
            currentFinOpsProjectRoot = null;
            currentFinOpsProjectName = null;
            currentFinOpsTaskCode = null;
            syncFinOpsScopeButtons();
            refreshFinOpsModal();
        }

        function navigateFinOpsBack() {
            if (currentFinOpsScope === 'global') {
                if (currentFinOpsTaskCode) {
                    currentFinOpsTaskCode = null;
                } else if (currentFinOpsProjectRoot) {
                    currentFinOpsProjectRoot = null;
                    currentFinOpsProjectName = null;
                }
            } else {
                currentFinOpsTaskCode = null;
            }
            refreshFinOpsModal();
        }

        function formatTokenCount(n) {
            const num = Number(n || 0);
            if (!Number.isFinite(num) || num <= 0) return '0';
            if (num >= 1000000) return (num / 1000000).toFixed(2) + 'M';
            if (num >= 1000) return (num / 1000).toFixed(1) + 'k';
            return String(Math.round(num));
        }

        function formatUsdCost(usd, hasCost) {
            if (hasCost === false || usd === null || usd === undefined || !Number.isFinite(Number(usd))) {
                return '-';
            }
            const val = Number(usd);
            if (val === 0) return '$0.0000';
            if (val < 0.01) return '$' + val.toFixed(4);
            return '$' + val.toFixed(3);
        }

        function updateFinOpsHeaderBadge(overview) {
            const badge = document.getElementById('finops-header-badge');
            if (!badge || !overview) return;
            if (Number(overview.total_cost_usd || 0) > 0) {
                badge.textContent = formatUsdCost(overview.total_cost_usd, true);
                if (badge.style) badge.style.display = 'inline';
            } else if (Number(overview.total_tokens || 0) > 0) {
                badge.textContent = formatTokenCount(overview.total_tokens);
                if (badge.style) badge.style.display = 'inline';
            } else {
                badge.textContent = '';
                if (badge.style) badge.style.display = 'none';
            }
        }

        function openFinOpsModal(taskCode, opts) {
            const options = opts || {};
            const trimmedTask = (taskCode && String(taskCode).trim()) ? String(taskCode).trim() : null;
            if (options.scope === 'global') {
                currentFinOpsScope = 'global';
                currentFinOpsProjectRoot = options.projectRoot || null;
                currentFinOpsProjectName = options.projectName || null;
                currentFinOpsTaskCode = trimmedTask;
            } else if (trimmedTask) {
                currentFinOpsScope = 'project';
                currentFinOpsProjectRoot = null;
                currentFinOpsProjectName = null;
                currentFinOpsTaskCode = trimmedTask;
            } else {
                currentFinOpsScope = options.scope === 'global' ? 'global' : 'project';
                currentFinOpsProjectRoot = null;
                currentFinOpsProjectName = null;
                currentFinOpsTaskCode = null;
            }
            syncFinOpsScopeButtons();
            const modal = document.getElementById('finops-modal');
            if (modal) modal.classList.add('open');
            refreshFinOpsModal();
        }

        function closeFinOpsModal() {
            const modal = document.getElementById('finops-modal');
            if (modal) modal.classList.remove('open');
        }

        let docsFrameLoaded = false;
        function openDocsModal() {
            const modal = document.getElementById('docs-modal');
            const frame = document.getElementById('docs-modal-frame');
            if (frame && !docsFrameLoaded) {
                frame.src = '/docs';
                docsFrameLoaded = true;
            }
            if (modal) modal.classList.add('open');
        }

        function closeDocsModal() {
            const modal = document.getElementById('docs-modal');
            if (modal) modal.classList.remove('open');
        }

        function renderFinOpsKpis(inputTokens, outputTokens, cacheRead, cacheWrite, costUsd, hasCost) {
            const inEl = document.getElementById('finops-kpi-input');
            const outEl = document.getElementById('finops-kpi-output');
            const cacheEl = document.getElementById('finops-kpi-cache');
            const costEl = document.getElementById('finops-kpi-cost');
            if (inEl) inEl.textContent = formatTokenCount(inputTokens);
            if (outEl) outEl.textContent = formatTokenCount(outputTokens);
            if (cacheEl) {
                const denom = Number(inputTokens || 0) + Number(cacheRead || 0);
                const hitPct = denom > 0 ? Math.round((Number(cacheRead || 0) / denom) * 100) : 0;
                cacheEl.textContent = formatTokenCount(cacheRead) + ' / ' + formatTokenCount(cacheWrite) + (hitPct > 0 ? ' (' + hitPct + '% hit)' : '');
            }
            if (costEl) costEl.textContent = formatUsdCost(costUsd, hasCost);
        }

        function renderFinOpsTaskTable(container, list, projectRootAttr) {
            if (list.length === 0) {
                container.innerHTML = '<div class="empty-placeholder">No FinOps token telemetry recorded yet. Run a task with <code>dusky --flow</code> to capture zero-proxy provider token usage.</div>';
                return;
            }
            const projAttr = projectRootAttr ? ' data-finops-project="' + escapeHtml(projectRootAttr) + '"' : '';
            const rowsHtml = list.map(item => {
                const modelsText = Array.isArray(item.models) && item.models.length > 0 ? item.models.join(', ') : '-';
                return '<tr>'
                    + '<td><button type="button" class="finops-task-link" data-finops-task="' + escapeHtml(item.task_code) + '"' + projAttr + '>' + escapeHtml(item.task_code) + '</button></td>'
                    + '<td class="num">' + escapeHtml(String(item.runs || 0)) + ' / ' + escapeHtml(String(item.stages_recorded || 0)) + '</td>'
                    + '<td><code>' + escapeHtml(modelsText) + '</code></td>'
                    + '<td class="num">' + escapeHtml(formatTokenCount(item.input_tokens)) + '</td>'
                    + '<td class="num">' + escapeHtml(formatTokenCount(item.output_tokens)) + '</td>'
                    + '<td class="num">' + escapeHtml(formatTokenCount(item.cache_read_tokens)) + '</td>'
                    + '<td class="num"><strong>' + escapeHtml(formatTokenCount(item.total_tokens)) + '</strong></td>'
                    + '<td class="num">' + escapeHtml(formatUsdCost(item.cost_usd, item.has_cost)) + '</td>'
                    + '</tr>';
            }).join('');
            container.innerHTML = '<table class="finops-table">'
                + '<thead><tr><th>Task</th><th class="num">Runs / Stages</th><th>Models</th><th class="num">Input</th><th class="num">Output</th><th class="num">Cache Read</th><th class="num">Total</th><th class="num">Est. Cost</th></tr></thead>'
                + '<tbody>' + rowsHtml + '</tbody></table>';
        }

        function loadFinOpsTaskStageDetailView(seq, { titleEl, backBtn, subtitleEl, container }) {
            const code = currentFinOpsTaskCode;
            const isGlobalTask = currentFinOpsScope === 'global' && currentFinOpsProjectRoot;
            if (titleEl) {
                titleEl.textContent = isGlobalTask && currentFinOpsProjectName
                    ? 'FinOps Telemetry — ' + currentFinOpsProjectName + ' / ' + code
                    : 'FinOps Telemetry — ' + code;
            }
            if (backBtn) {
                backBtn.textContent = isGlobalTask && currentFinOpsProjectName
                    ? '← ' + currentFinOpsProjectName
                    : '← All Tasks';
                if (backBtn.style) backBtn.style.display = 'inline-flex';
            }
            const url = isGlobalTask
                ? '/api/tasks/' + encodeURIComponent(code) + '/finops?scope=global&project=' + encodeURIComponent(currentFinOpsProjectRoot)
                : '/api/tasks/' + encodeURIComponent(code) + '/finops';
            duskyFetch(url)
                .then(r => {
                    if (!r.ok) throw new Error('Failed to load FinOps data for ' + code);
                    return r.json();
                })
                .then(detail => {
                    if (seq !== finopsRequestSeq) return;
                    const s = detail.summary || {};
                    renderFinOpsKpis(s.input_tokens, s.output_tokens, s.cache_read_tokens, s.cache_write_tokens, s.cost_usd, s.has_cost);
                    if (subtitleEl) {
                        const models = Array.isArray(s.models) && s.models.length > 0 ? s.models.join(', ') : 'No models recorded yet';
                        const projPrefix = isGlobalTask ? 'Project: ' + currentFinOpsProjectRoot + ' • ' : '';
                        subtitleEl.textContent = projPrefix + 'Runs: ' + (s.runs || 0) + ' • Phases: ' + (s.stages_recorded || 0) + ' • Models: ' + models;
                    }
                    const phases = Array.isArray(detail.phases) ? detail.phases : [];
                    if (!container) return;
                    if (phases.length === 0) {
                        container.innerHTML = '<div class="empty-placeholder">No token telemetry recorded for ' + escapeHtml(code) + ' yet. Run this task via <code>dusky --flow</code> to populate FinOps data.</div>';
                        return;
                    }
                    const rowsHtml = phases.map(p => {
                        return '<tr>'
                            + '<td><strong>' + escapeHtml(p.phase) + '</strong></td>'
                            + '<td>' + escapeHtml(p.status) + '</td>'
                            + '<td><code>' + escapeHtml(p.model || '-') + '</code></td>'
                            + '<td class="num">' + escapeHtml(formatTokenCount(p.input_tokens)) + '</td>'
                            + '<td class="num">' + escapeHtml(formatTokenCount(p.output_tokens)) + '</td>'
                            + '<td class="num">' + escapeHtml(formatTokenCount(p.cache_read_tokens)) + '</td>'
                            + '<td class="num">' + escapeHtml(formatTokenCount(p.cache_write_tokens)) + '</td>'
                            + '<td class="num"><strong>' + escapeHtml(formatTokenCount(p.total_tokens)) + '</strong></td>'
                            + '<td class="num">' + escapeHtml(formatUsdCost(p.cost_usd, p.cost_usd !== null && p.cost_usd !== undefined)) + '</td>'
                            + '<td class="num">' + escapeHtml(formatDurationMs(p.duration_ms)) + '</td>'
                            + '</tr>';
                    }).join('');
                    container.innerHTML = '<table class="finops-table">'
                        + '<thead><tr><th>Phase</th><th>Status</th><th>Model</th><th class="num">Input</th><th class="num">Output</th><th class="num">Cache Read</th><th class="num">Cache Write</th><th class="num">Total</th><th class="num">Est. Cost</th><th class="num">Duration</th></tr></thead>'
                        + '<tbody>' + rowsHtml + '</tbody></table>';
                })
                .catch(err => {
                    if (seq !== finopsRequestSeq) return;
                    if (container) container.innerHTML = '<div class="empty-placeholder">Error loading FinOps telemetry: ' + escapeHtml(err.message) + '</div>';
                });
        }

        function loadFinOpsGlobalProjectTasksView(seq, { titleEl, backBtn, subtitleEl, container }) {
            const projRoot = currentFinOpsProjectRoot;
            const projLabel = currentFinOpsProjectName || projRoot;
            if (titleEl) titleEl.textContent = 'FinOps Telemetry — ' + projLabel;
            if (backBtn) {
                backBtn.textContent = '← All Projects';
                if (backBtn.style) backBtn.style.display = 'inline-flex';
            }
            duskyFetch('/api/finops?scope=global&project=' + encodeURIComponent(projRoot))
                .then(r => {
                    if (!r.ok) throw new Error('Failed to load project FinOps telemetry');
                    return r.json();
                })
                .then(overview => {
                    if (seq !== finopsRequestSeq) return;
                    const list = Array.isArray(overview.tasks) ? overview.tasks : [];
                    const anyCost = list.some(item => item && item.has_cost);
                    renderFinOpsKpis(
                        overview.total_input_tokens,
                        overview.total_output_tokens,
                        overview.total_cache_read_tokens,
                        overview.total_cache_write_tokens,
                        overview.total_cost_usd,
                        anyCost
                    );
                    if (subtitleEl) {
                        subtitleEl.textContent = 'Project: ' + projRoot + ' • Tasks: ' + (overview.tracked_tasks || 0) + ' • Total tokens: ' + formatTokenCount(overview.total_tokens) + ' • Click any task for per-stage spend.';
                    }
                    if (container) renderFinOpsTaskTable(container, list, projRoot);
                })
                .catch(err => {
                    if (seq !== finopsRequestSeq) return;
                    if (container) container.innerHTML = '<div class="empty-placeholder">Error loading project FinOps telemetry: ' + escapeHtml(err.message) + '</div>';
                });
        }

        function loadFinOpsGlobalProjectsOverview(seq, { titleEl, backBtn, subtitleEl, container }) {
            if (titleEl) titleEl.textContent = 'FinOps Telemetry — Global (All Projects)';
            if (backBtn && backBtn.style) backBtn.style.display = 'none';
            duskyFetch('/api/finops?scope=global')
                .then(r => {
                    if (!r.ok) throw new Error('Failed to load global FinOps overview');
                    return r.json();
                })
                .then(overview => {
                    if (seq !== finopsRequestSeq) return;
                    const projects = Array.isArray(overview.projects) ? overview.projects : [];
                    const anyCost = Boolean(overview.has_cost) || projects.some(p => p && p.has_cost);
                    renderFinOpsKpis(
                        overview.total_input_tokens,
                        overview.total_output_tokens,
                        overview.total_cache_read_tokens,
                        overview.total_cache_write_tokens,
                        overview.total_cost_usd,
                        anyCost
                    );
                    if (subtitleEl) {
                        const storeHint = overview.store_path ? ' • Store: ' + overview.store_path : '';
                        subtitleEl.textContent = 'Projects: ' + (overview.tracked_projects || 0) + ' • Tasks: ' + (overview.tracked_tasks || 0) + ' • Total tokens: ' + formatTokenCount(overview.total_tokens) + storeHint;
                    }
                    if (!container) return;
                    if (projects.length === 0) {
                        container.innerHTML = '<div class="empty-placeholder">No global FinOps telemetry recorded in <code>~/.dusky/finops.db</code> yet. Run a task with <code>dusky --flow</code> from any repository to populate cross-project telemetry.</div>';
                        return;
                    }
                    const rowsHtml = projects.map(proj => {
                        const modelsText = Array.isArray(proj.models) && proj.models.length > 0 ? proj.models.join(', ') : '-';
                        const currentBadge = proj.is_current_project ? '<span class="finops-current-pill">Current</span>' : '';
                        return '<tr>'
                            + '<td><button type="button" class="finops-task-link" data-finops-project="' + escapeHtml(proj.project_root) + '" data-finops-project-name="' + escapeHtml(proj.project_name) + '">' + escapeHtml(proj.project_name) + '</button>' + currentBadge + '<span class="finops-project-subpath" title="' + escapeHtml(proj.project_root) + '">' + escapeHtml(proj.project_root) + '</span></td>'
                            + '<td class="num">' + escapeHtml(String(proj.tracked_tasks || 0)) + ' / ' + escapeHtml(String(proj.stages_recorded || 0)) + '</td>'
                            + '<td><code>' + escapeHtml(modelsText) + '</code></td>'
                            + '<td class="num">' + escapeHtml(formatTokenCount(proj.input_tokens)) + '</td>'
                            + '<td class="num">' + escapeHtml(formatTokenCount(proj.output_tokens)) + '</td>'
                            + '<td class="num">' + escapeHtml(formatTokenCount(proj.cache_read_tokens)) + '</td>'
                            + '<td class="num"><strong>' + escapeHtml(formatTokenCount(proj.total_tokens)) + '</strong></td>'
                            + '<td class="num">' + escapeHtml(formatUsdCost(proj.cost_usd, proj.has_cost)) + '</td>'
                            + '</tr>';
                    }).join('');
                    container.innerHTML = '<table class="finops-table">'
                        + '<thead><tr><th>Project</th><th class="num">Tasks / Stages</th><th>Models</th><th class="num">Input</th><th class="num">Output</th><th class="num">Cache Read</th><th class="num">Total</th><th class="num">Est. Cost</th></tr></thead>'
                        + '<tbody>' + rowsHtml + '</tbody></table>';
                })
                .catch(err => {
                    if (seq !== finopsRequestSeq) return;
                    if (container) container.innerHTML = '<div class="empty-placeholder">Error loading global FinOps telemetry: ' + escapeHtml(err.message) + '</div>';
                });
        }

        function loadFinOpsCurrentProjectOverview(seq, { titleEl, backBtn, subtitleEl, container }) {
            if (titleEl) titleEl.textContent = 'FinOps Telemetry — This Project';
            if (backBtn && backBtn.style) backBtn.style.display = 'none';
            duskyFetch('/api/finops')
                .then(r => {
                    if (!r.ok) throw new Error('Failed to load workspace FinOps overview');
                    return r.json();
                })
                .then(overview => {
                    if (seq !== finopsRequestSeq) return;
                    const list = Array.isArray(overview.tasks) ? overview.tasks : [];
                    const anyCost = list.some(item => item && item.has_cost);
                    updateFinOpsHeaderBadge(overview);
                    renderFinOpsKpis(
                        overview.total_input_tokens,
                        overview.total_output_tokens,
                        overview.total_cache_read_tokens,
                        overview.total_cache_write_tokens,
                        overview.total_cost_usd,
                        anyCost
                    );
                    if (titleEl && overview.project_name) {
                        titleEl.textContent = 'FinOps Telemetry — ' + overview.project_name;
                    }
                    if (subtitleEl) {
                        const projHint = overview.project_root ? 'Project: ' + overview.project_root + ' • ' : '';
                        subtitleEl.textContent = projHint + 'Tasks with telemetry: ' + (overview.tracked_tasks || 0) + ' • Total tokens: ' + formatTokenCount(overview.total_tokens) + ' • Click any task to inspect per-stage spend.';
                    }
                    if (container) renderFinOpsTaskTable(container, list, null);
                })
                .catch(err => {
                    if (seq !== finopsRequestSeq) return;
                    if (container) container.innerHTML = '<div class="empty-placeholder">Error loading FinOps telemetry: ' + escapeHtml(err.message) + '</div>';
                });
        }

        function refreshFinOpsModal() {
            const seq = ++finopsRequestSeq;
            const elements = {
                titleEl: document.getElementById('finops-modal-title'),
                backBtn: document.getElementById('finops-back-btn'),
                subtitleEl: document.getElementById('finops-subtitle'),
                container: document.getElementById('finops-table-container'),
            };
            syncFinOpsScopeButtons();
            if (elements.container) {
                elements.container.innerHTML = '<div class="empty-placeholder">Loading FinOps telemetry...</div>';
            }
            if (currentFinOpsTaskCode) {
                loadFinOpsTaskStageDetailView(seq, elements);
                return;
            }
            if (currentFinOpsScope === 'global' && currentFinOpsProjectRoot) {
                loadFinOpsGlobalProjectTasksView(seq, elements);
                return;
            }
            if (currentFinOpsScope === 'global') {
                loadFinOpsGlobalProjectsOverview(seq, elements);
                return;
            }
            loadFinOpsCurrentProjectOverview(seq, elements);
        }

        function updateReposHeaderBadge(repos) {
            const badge = document.getElementById('repos-header-badge');
            if (!badge) return;
            const list = Array.isArray(repos) ? repos : [];
            if (list.length > 1) {
                const selCount = list.filter(r => r.selected).length;
                badge.textContent = selCount + '/' + list.length;
                badge.style.display = 'inline';
            } else {
                badge.style.display = 'none';
            }
        }

        window.selectedNewTaskRepoIds = [];

        function renderNewTaskRepoTags() {
            const tagsEl = document.getElementById('task-repo-tags');
            if (!tagsEl) return;
            const repos = Array.isArray(window.registeredRepositories) ? window.registeredRepositories : [];
            const selectedIds = Array.isArray(window.selectedNewTaskRepoIds) ? window.selectedNewTaskRepoIds : [];
            tagsEl.innerHTML = selectedIds.map((rid, idx) => {
                const repo = repos.find(r => String(r.id) === String(rid));
                if (!repo) return '';
                const colorIdx = ((Number(repo.color_index || 0) % 7) + 7) % 7;
                const safeId = escapeHtml(String(repo.id));
                const safeName = escapeHtml(String(repo.name));
                const roleTitle = idx === 0 ? 'Primary repository (hosts task artefacts)' : 'Additional scoped repository';
                const removeBtn = selectedIds.length > 1
                    ? '<button type="button" class="repo-tag-remove" onclick="removeNewTaskRepoTag(\'' + safeId + '\')" title="Remove ' + safeName + ' from task scope" aria-label="Remove ' + safeName + '">&times;</button>'
                    : '';
                return '<span class="repo-tag-chip" data-repo-tag="' + safeId + '" title="' + escapeHtml(roleTitle + ' — ' + repo.path) + '">'
                    + '<span class="repo-swatch" style="background:var(--repo-pastel-' + colorIdx + ');"></span>'
                    + '<span>' + safeName + '</span>'
                    + removeBtn
                    + '</span>';
            }).join('');
        }

        function handleAddTaskRepoFromSelect(repoId) {
            const rid = String(repoId || '').trim();
            if (!rid) return;
            if (!Array.isArray(window.selectedNewTaskRepoIds)) window.selectedNewTaskRepoIds = [];
            if (!window.selectedNewTaskRepoIds.includes(rid)) {
                window.selectedNewTaskRepoIds.push(rid);
            }
            syncNewTaskRepoPicker();
        }

        function removeNewTaskRepoTag(repoId) {
            const rid = String(repoId || '').trim();
            if (!Array.isArray(window.selectedNewTaskRepoIds) || window.selectedNewTaskRepoIds.length <= 1) return;
            window.selectedNewTaskRepoIds = window.selectedNewTaskRepoIds.filter(id => String(id) !== rid);
            syncNewTaskRepoPicker();
        }

        function syncNewTaskRepoPicker() {
            const group = document.getElementById('task-repo-group');
            const select = document.getElementById('task-repo');
            const dropdown = document.getElementById('task-repo-dropdown');
            if (!group || !select) return;
            const repos = Array.isArray(window.registeredRepositories) ? window.registeredRepositories : [];
            if (repos.length <= 1) {
                group.hidden = true;
                window.selectedNewTaskRepoIds = [];
                select.innerHTML = '';
                syncDuskySelectUi('task-repo', []);
                renderNewTaskRepoTags();
                return;
            }
            group.hidden = false;
            const validIds = new Set(repos.map(r => String(r.id)));
            window.selectedNewTaskRepoIds = (Array.isArray(window.selectedNewTaskRepoIds) ? window.selectedNewTaskRepoIds : [])
                .map(String)
                .filter(id => validIds.has(id));
            if (window.selectedNewTaskRepoIds.length === 0) {
                const defaultRepo = repos.find(r => r.selected) || repos[0];
                if (defaultRepo) window.selectedNewTaskRepoIds = [String(defaultRepo.id)];
            }
            renderNewTaskRepoTags();
            const remaining = repos.filter(r => !window.selectedNewTaskRepoIds.includes(String(r.id)));
            if (dropdown) dropdown.style.display = remaining.length > 0 ? '' : 'none';
            const opts = [{ value: '', label: '+ Add repository to scope...' }].concat(
                remaining.map(r => ({ value: String(r.id), label: String(r.name) }))
            );
            select.innerHTML = opts.map(o => '<option value="' + escapeHtml(o.value) + '">' + escapeHtml(o.label) + '</option>').join('');
            select.value = '';
            syncDuskySelectUi('task-repo', opts);
            syncNewTaskWorktreePicker();
        }

        function renderRepositoriesList() {
            const container = document.getElementById('repos-list');
            if (!container) return;
            const repos = Array.isArray(window.registeredRepositories) ? window.registeredRepositories : [];
            if (repos.length === 0) {
                container.innerHTML = '<div class="empty-placeholder">No repositories registered yet. Add a Git project folder below.</div>';
                return;
            }
            container.innerHTML = repos.map(r => {
                const colorIdx = ((Number(r.color_index || 0) % 7) + 7) % 7;
                const safeId = escapeHtml(String(r.id));
                const safeName = escapeHtml(String(r.name));
                const safePath = escapeHtml(String(r.path));
                const checked = r.selected ? 'checked' : '';
                const isEditing = window.editingRepoId === String(r.id);
                const nameArea = isEditing
                    ? '<div style="display:flex; gap:0.35rem; align-items:center;"><input type="text" id="repo-rename-input-' + safeId + '" value="' + safeName + '" style="padding:0.2rem 0.45rem; font-size:0.82rem; border-radius:5px; border:1px solid var(--border); background:var(--bg-surface); color:var(--text-main); flex:1;" onkeydown="handleRepoRenameKeydown(event, \'' + safeId + '\')" /><button type="button" class="action-btn btn-primary" style="padding:0.2rem 0.5rem; font-size:0.72rem;" onclick="saveRepositoryRename(\'' + safeId + '\')">Save</button><button type="button" class="action-btn" style="padding:0.2rem 0.45rem; font-size:0.72rem;" onclick="cancelRepositoryRename()">Cancel</button></div>'
                    : '<div style="font-weight:600; font-size:0.86rem;">' + safeName + '</div>';
                return '<div class="repo-list-row" data-repo-row="' + safeId + '">'
                    + '<div class="repo-list-main">'
                    + '<input type="checkbox" ' + checked + ' onchange="toggleRepositorySelected(\'' + safeId + '\', this.checked)" aria-label="Show tasks from ' + safeName + '" style="cursor:pointer;" />'
                    + '<span class="repo-swatch" style="background:var(--repo-pastel-' + colorIdx + '); width:12px; height:12px;" title="Assigned card colour"></span>'
                    + '<div style="min-width:0; flex:1;">' + nameArea + '<span class="repo-path-mono" title="' + safePath + '">' + safePath + '</span></div>'
                    + '</div>'
                    + '<div style="display:flex; gap:0.35rem; flex-shrink:0;">'
                    + (!isEditing ? '<button type="button" class="action-btn" style="padding:0.25rem 0.5rem; font-size:0.75rem;" onclick="startRepositoryRename(\'' + safeId + '\')">Rename</button>' : '')
                    + '<button type="button" class="action-btn" style="padding:0.25rem 0.5rem; font-size:0.75rem; color:#ef4444;" onclick="deleteRepository(\'' + safeId + '\')">Remove</button>'
                    + '</div>'
                    + '</div>';
            }).join('');
        }

        function loadRepositories() {
            return duskyFetch('/api/repositories')
                .then(r => r.ok ? r.json() : [])
                .then(repos => {
                    window.registeredRepositories = Array.isArray(repos) ? repos : [];
                    updateReposHeaderBadge(window.registeredRepositories);
                    renderRepositoriesList();
                    syncNewTaskRepoPicker();
                    return window.registeredRepositories;
                })
                .catch(() => []);
        }

        function openReposModal() {
            const modal = document.getElementById('repos-modal');
            if (modal) modal.classList.add('open');
            const errEl = document.getElementById('repo-form-error');
            if (errEl) { errEl.hidden = true; errEl.textContent = ''; }
            loadRepositories();
        }

        function closeReposModal() {
            const modal = document.getElementById('repos-modal');
            if (modal) modal.classList.remove('open');
        }

        function handleAddRepository(e) {
            e.preventDefault();
            const errEl = document.getElementById('repo-form-error');
            if (errEl) { errEl.hidden = true; errEl.textContent = ''; }
            const nameInput = document.getElementById('repo-name-input');
            const pathInput = document.getElementById('repo-path-input');
            const name = nameInput ? nameInput.value.trim() : '';
            const path = pathInput ? pathInput.value.trim() : '';
            duskyFetch('/api/repositories', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ name: name, path: path, selected: true })
            })
            .then(async r => {
                const data = await r.json().catch(() => ({}));
                if (!r.ok) throw new Error(data.error || ('Failed to add repository (HTTP ' + r.status + ')'));
                return data;
            })
            .then(rec => {
                if (nameInput) nameInput.value = '';
                if (pathInput) pathInput.value = '';
                showToast('Added repository: ' + (rec.name || name), false);
                loadRepositories().then(() => fetchTasks());
            })
            .catch(err => {
                if (errEl) {
                    errEl.textContent = err.message || 'Could not register repository';
                    errEl.hidden = false;
                }
            });
        }

        function toggleRepositorySelected(id, selected) {
            duskyFetch('/api/repositories/' + encodeURIComponent(id), {
                method: 'PATCH',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ selected: Boolean(selected) })
            })
            .then(async r => {
                if (!r.ok) {
                    const data = await r.json().catch(() => ({}));
                    throw new Error(data.error || 'Failed to update repository');
                }
                return r.json();
            })
            .then(() => loadRepositories().then(() => fetchTasks()))
            .catch(err => {
                showToast(err.message || 'Failed to update repository', true);
                loadRepositories();
            });
        }

        window.editingRepoId = null;

        function startRepositoryRename(id) {
            window.editingRepoId = String(id);
            renderRepositoriesList();
            const inp = document.getElementById('repo-rename-input-' + id);
            if (inp) { inp.focus(); inp.select(); }
        }

        function cancelRepositoryRename() {
            window.editingRepoId = null;
            renderRepositoriesList();
        }

        function handleRepoRenameKeydown(ev, id) {
            if (ev.key === 'Enter') {
                ev.preventDefault();
                saveRepositoryRename(id);
            } else if (ev.key === 'Escape') {
                ev.preventDefault();
                cancelRepositoryRename();
            }
        }

        function saveRepositoryRename(id) {
            const inp = document.getElementById('repo-rename-input-' + id);
            const trimmed = inp ? inp.value.trim() : '';
            if (!trimmed) {
                showToast('Repository name must not be empty', true);
                return;
            }
            duskyFetch('/api/repositories/' + encodeURIComponent(id), {
                method: 'PATCH',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ name: trimmed })
            })
            .then(async r => {
                if (!r.ok) {
                    const data = await r.json().catch(() => ({}));
                    throw new Error(data.error || 'Failed to rename repository');
                }
                return r.json();
            })
            .then(() => {
                window.editingRepoId = null;
                showToast('Renamed repository to ' + trimmed, false);
                loadRepositories().then(() => fetchTasks());
            })
            .catch(err => showToast(err.message || 'Failed to rename repository', true));
        }

        function deleteRepository(id) {
            const repo = (window.registeredRepositories || []).find(r => r.id === id);
            const label = repo ? repo.name : id;
            duskyFetch('/api/repositories/' + encodeURIComponent(id), {
                method: 'DELETE'
            })
            .then(async r => {
                if (!r.ok) {
                    const data = await r.json().catch(() => ({}));
                    throw new Error(data.error || 'Failed to remove repository');
                }
                showToast('Removed repository: ' + label, false);
                loadRepositories().then(() => fetchTasks());
            })
            .catch(err => showToast(err.message || 'Failed to remove repository', true));
        }

        const BOARD_CACHE_KEY = 'dusky_board_tasks_cache_v1';
        let lastTasksEtag = null;
        let lastRenderedTasksJson = null;

        function hasLiveTickingTasks(tasks) {
            if (!Array.isArray(tasks)) return false;
            return tasks.some(t => t && ((!t.paused && Boolean(t.pid)) || Boolean(t.blocked_since)));
        }

        function clearBoardLoadingState() {
            const board = document.getElementById('task-board');
            if (!board) return;
            board.classList.remove('board-loading', 'board-refreshing-cache');
            board.removeAttribute('aria-busy');
        }

        function hydrateCachedBoard() {
            try {
                const raw = window.sessionStorage ? window.sessionStorage.getItem(BOARD_CACHE_KEY) : null;
                if (!raw) return false;
                const cached = JSON.parse(raw);
                if (!Array.isArray(cached) || cached.length === 0) return false;
                const board = document.getElementById('task-board');
                renderTasks(cached);
                if (board) {
                    board.classList.remove('board-loading');
                    board.classList.add('board-refreshing-cache');
                    board.setAttribute('aria-busy', 'true');
                }
                return true;
            } catch (_) {
                return false;
            }
        }

        function fetchTasks() {
            const opts = lastTasksEtag ? { headers: { 'If-None-Match': lastTasksEtag } } : {};
            return duskyFetch('/api/tasks', opts)
                .then(r => {
                    if (r.status === 304) {
                        clearBoardLoadingState();
                        if (hasLiveTickingTasks(window.lastLoadedTasks)) {
                            renderTasks(window.lastLoadedTasks);
                        }
                        return null;
                    }
                    const nextEtag = r.headers && typeof r.headers.get === 'function' ? r.headers.get('ETag') : null;
                    if (nextEtag) lastTasksEtag = nextEtag;
                    return r.json();
                })
                .then(tasks => {
                    if (!Array.isArray(tasks)) return;
                    const rawJson = JSON.stringify(tasks);
                    try {
                        if (window.sessionStorage) {
                            window.sessionStorage.setItem(BOARD_CACHE_KEY, rawJson);
                        }
                    } catch (_) {}
                    const board = document.getElementById('task-board');
                    const wasLoading = Boolean(board && (board.classList.contains('board-loading') || board.classList.contains('board-refreshing-cache')));
                    clearBoardLoadingState();
                    if (!wasLoading && rawJson === lastRenderedTasksJson && !hasLiveTickingTasks(tasks)) {
                        return;
                    }
                    lastRenderedTasksJson = rawJson;
                    renderTasks(tasks);
                })
                .catch(() => {
                    clearBoardLoadingState();
                });
        }

        const QUOTA_PROVIDERS = ['gemini', 'cursor'];

        function applyQuotaPauseSettings(cfg) {
            const config = cfg || {};
            const enabled = document.getElementById('setting-quota-pause-enabled');
            if (enabled) enabled.checked = Boolean(config.enabled);
            const autoResume = document.getElementById('setting-quota-auto-resume');
            if (autoResume) autoResume.checked = config.auto_resume !== false;
            QUOTA_PROVIDERS.forEach(name => {
                const policy = config[name] || {};
                const set = (suffix, value) => {
                    const el = document.getElementById('setting-quota-' + name + '-' + suffix);
                    if (el && value !== undefined && value !== null) el.value = value;
                };
                set('mode', policy.mode || 'off');
                set('start', policy.window_start || '09:00');
                set('end', policy.window_end || '17:00');
                set('min-pct', policy.min_remaining_pct === undefined ? 10 : policy.min_remaining_pct);
            });
        }

        function collectQuotaPauseSettings() {
            const read = (name, suffix, fallback) => {
                const el = document.getElementById('setting-quota-' + name + '-' + suffix);
                return el && el.value !== '' ? el.value : fallback;
            };
            const config = {
                enabled: Boolean((document.getElementById('setting-quota-pause-enabled') || {}).checked),
                auto_resume: (document.getElementById('setting-quota-auto-resume') || { checked: true }).checked,
                finops_poll_sec: 60
            };
            QUOTA_PROVIDERS.forEach(name => {
                const pct = parseInt(read(name, 'min-pct', '10'), 10);
                config[name] = {
                    mode: read(name, 'mode', 'off'),
                    window_start: read(name, 'start', '09:00'),
                    window_end: read(name, 'end', '17:00'),
                    utc_offset_minutes: 0,
                    min_remaining_pct: Number.isFinite(pct) ? Math.min(100, Math.max(0, pct)) : 10
                };
            });
            return config;
        }

        function renderQuotaPauseBanner(latch) {
            const banner = document.getElementById('quota-pause-banner');
            if (!banner) return;
            if (!latch || !latch.active) {
                banner.hidden = true;
                return;
            }
            const scope = (latch.providers && latch.providers.length ? latch.providers : ['all']).join(', ');
            const interrupted = (latch.snapshot || []).length;
            const detail = document.getElementById('quota-pause-detail');
            if (detail) {
                detail.textContent = ' (' + scope + ', ' + latch.source + '): ' + (latch.reason || 'no reason recorded') +
                    (interrupted ? ' \u2022 ' + interrupted + ' interrupted task(s) will resume' : '');
            }
            banner.hidden = false;
        }

        function refreshQuotaPauseBanner() {
            duskyFetch('/api/system/quota-status')
                .then(r => (r.ok ? r.json() : null))
                .then(data => renderQuotaPauseBanner(data && data.latch))
                .catch(() => {});
        }

        function manualQuotaPause() {
            duskyFetch('/api/system/quota-pause', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ providers: ['all'], reason: 'Manual operator pause' })
            })
                .then(r => r.json().then(j => { if (!r.ok) throw new Error(j.error || 'Server error'); return j; }))
                .then(data => {
                    renderQuotaPauseBanner(data.latch);
                    showToast('Quota pause active; running workers were stopped', false);
                    refreshBoard();
                })
                .catch(err => showToast('Failed to pause: ' + err.message, true));
        }

        function resumeQuotaPause() {
            duskyFetch('/api/system/quota-resume', { method: 'POST' })
                .then(r => r.json().then(j => { if (!r.ok) throw new Error(j.error || 'Server error'); return j; }))
                .then(data => {
                    renderQuotaPauseBanner(data.latch);
                    showToast(data.message || 'Workload resumed', false);
                    refreshBoard();
                })
                .catch(err => showToast('Failed to resume: ' + err.message, true));
        }

        function focusProviderSettingsSection() {
            const section = document.getElementById('provider-settings-section');
            if (!section) return;
            section.scrollIntoView({ behavior: 'smooth', block: 'center' });
            const firstInput = section.querySelector('.provider-setting-input');
            if (firstInput && typeof firstInput.focus === 'function') {
                firstInput.focus();
            }
        }

        function refreshBoardSecondaryMetadata() {
            refreshQuotaPauseBanner();
            duskyFetch('/api/health')
                .then(r => r.json())
                .then(data => {
                    document.getElementById('health-label').textContent = 'Service: ' + data.service + ' (' + data.status + ')';
                })
                .catch(() => {
                    document.getElementById('health-label').textContent = 'Disconnected';
                });
            loadSettings(false);
            loadRepositories();
            duskyFetch('/api/finops')
                .then(r => r.ok ? r.json() : null)
                .then(ov => { if (ov) updateFinOpsHeaderBadge(ov); })
                .catch(() => {});
        }

        function pollTasksOnly() {
            fetchTasks();
        }

        function refreshBoard() {
            fetchTasks().finally(refreshBoardSecondaryMetadata);
        }

        (function wireDelegatedModalActions() {
            const inspectorModal = document.getElementById('log-inspector-modal');
            if (inspectorModal && typeof inspectorModal.addEventListener === 'function') {
                inspectorModal.addEventListener('click', (ev) => {
                    const target = ev.target && typeof ev.target.closest === 'function'
                        ? ev.target.closest('[data-inspector-action]')
                        : null;
                    if (!target) return;
                    const action = target.getAttribute('data-inspector-action');
                    if (action === 'verdict') {
                        const code = target.getAttribute('data-task-code');
                        const stage = target.getAttribute('data-stage');
                        const verdict = target.getAttribute('data-verdict');
                        if (code && stage && verdict) overrideVerdict(code, stage, verdict);
                    } else if (action === 'rerun') {
                        const code = target.getAttribute('data-task-code');
                        const stage = target.getAttribute('data-stage');
                        if (code && stage) rerunStage(code, stage);
                    } else if (action === 'answer') {
                        const code = target.getAttribute('data-task-code');
                        if (code) promptTaskAnswer(code);
                    } else if (action === 'promote-wwsd') {
                        const entryId = target.getAttribute('data-wwsd-entry-id');
                        if (entryId) promoteAuditEntryToWwsd(entryId);
                    }
                });
            }
            const binContainer = document.getElementById('bin-items-container');
            if (binContainer && typeof binContainer.addEventListener === 'function') {
                binContainer.addEventListener('click', (ev) => {
                    if (!ev.target || typeof ev.target.closest !== 'function') return;
                    const viewBtn = ev.target.closest('[data-view-code]');
                    if (viewBtn) {
                        const viewCode = viewBtn.getAttribute('data-view-code');
                        if (viewCode) openDeletedTaskInspector(viewCode);
                        return;
                    }
                    const restoreBtn = ev.target.closest('[data-restore-code]');
                    if (restoreBtn) {
                        const code = restoreBtn.getAttribute('data-restore-code');
                        if (code) restoreTask(code);
                    }
                });
            }
            const finopsTable = document.getElementById('finops-table-container');
            if (finopsTable && typeof finopsTable.addEventListener === 'function') {
                finopsTable.addEventListener('click', (ev) => {
                    const taskBtn = ev.target && typeof ev.target.closest === 'function'
                        ? ev.target.closest('[data-finops-task]')
                        : null;
                    if (taskBtn) {
                        const code = taskBtn.getAttribute('data-finops-task');
                        const proj = taskBtn.getAttribute('data-finops-project');
                        if (code) {
                            if (proj) {
                                openFinOpsModal(code, {
                                    scope: 'global',
                                    projectRoot: proj,
                                    projectName: currentFinOpsProjectName || proj,
                                });
                            } else {
                                openFinOpsModal(code);
                            }
                        }
                        return;
                    }
                    const projBtn = ev.target && typeof ev.target.closest === 'function'
                        ? ev.target.closest('[data-finops-project]')
                        : null;
                    if (projBtn) {
                        const root = projBtn.getAttribute('data-finops-project');
                        const name = projBtn.getAttribute('data-finops-project-name');
                        if (root) {
                            openFinOpsModal(null, {
                                scope: 'global',
                                projectRoot: root,
                                projectName: name || root,
                            });
                        }
                    }
                });
            }
        })();

        function updateSchedulesHeaderBadge(schedules) {
            const badge = document.getElementById('schedules-header-badge');
            if (!badge) return;
            const activeCount = Array.isArray(schedules) ? schedules.filter(s => s && s.enabled).length : 0;
            if (activeCount > 0) {
                badge.textContent = String(activeCount);
                badge.style.display = 'inline';
            } else {
                badge.style.display = 'none';
            }
        }

        function fetchSchedulesBadge() {
            return duskyFetch('/api/schedules')
                .then(r => r.ok ? r.json() : [])
                .then(list => {
                    window.registeredSchedules = Array.isArray(list) ? list : [];
                    updateSchedulesHeaderBadge(window.registeredSchedules);
                    return window.registeredSchedules;
                })
                .catch(() => []);
        }

        function formatScheduleCadence(cad) {
            if (!cad) return 'Custom';
            const kind = String(cad.kind || '').toLowerCase();
            const dows = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];
            if (kind === 'interval') {
                return 'Every ' + (cad.interval_minutes || 15) + ' min';
            }
            if (kind === 'hourly') {
                const hrs = Math.max(1, Math.round((cad.interval_minutes || 60) / 60));
                return hrs === 1 ? 'Hourly' : ('Every ' + hrs + 'h');
            }
            if (kind === 'daily') {
                return 'Daily at ' + (cad.time_of_day || '09:00');
            }
            if (kind === 'weekly') {
                const dow = dows[cad.day_of_week || 0] || 'Mon';
                return 'Weekly ' + dow + ' ' + (cad.time_of_day || '09:00');
            }
            return kind || 'Scheduled';
        }

        function renderSchedulesList() {
            const container = document.getElementById('schedules-list-container');
            if (!container) return;
            const list = Array.isArray(window.registeredSchedules) ? window.registeredSchedules : [];
            if (list.length === 0) {
                container.innerHTML = '<div style="color:var(--text-dim); font-size:0.85rem; padding:1rem 0;">No scheduled tasks configured yet. Click <strong>+ New Schedule</strong> to create one.</div>';
                return;
            }
            const reposById = new Map((window.registeredRepositories || []).map(r => [r.id, r]));
            container.innerHTML = list.map(s => {
                const pillClass = s.enabled ? 'active' : 'paused';
                const pillLabel = s.enabled ? 'Active' : 'Paused';
                const cadenceText = formatScheduleCadence(s.schedule);
                const nextText = s.next_run_at ? formatIsoTimestamp(s.next_run_at) : '—';
                const lastText = s.last_run_at ? formatIsoTimestamp(s.last_run_at) : 'Never';
                const lastCode = s.last_task_code ? (' (' + escapeHtml(s.last_task_code) + ')') : '';
                const repoBadges = (Array.isArray(s.repo_ids) && s.repo_ids.length > 0)
                    ? s.repo_ids.map(rid => {
                        const r = reposById.get(rid);
                        const label = r ? r.name : rid;
                        return '<span class="schedule-status-pill">' + escapeHtml(label) + '</span>';
                    }).join(' ')
                    : '';
                const safeId = escapeHtml(s.id);
                return '<div class="schedule-item" data-schedule-id="' + safeId + '">'
                    + '<div class="schedule-item-top">'
                    + '<div>'
                    + '<div style="display:flex; align-items:center; gap:0.45rem; flex-wrap:wrap;">'
                    + '<strong style="font-size:0.9rem;">' + escapeHtml(s.title) + '</strong>'
                    + '<span class="schedule-status-pill ' + pillClass + '">' + pillLabel + '</span>'
                    + '<span class="schedule-status-pill">' + escapeHtml(cadenceText) + '</span>'
                    + repoBadges
                    + '</div>'
                    + (s.description ? '<div style="font-size:0.78rem; color:var(--text-dim); margin-top:0.25rem;">' + escapeHtml(s.description) + '</div>' : '')
                    + '</div>'
                    + '<div style="display:flex; gap:0.35rem; flex-shrink:0;">'
                    + '<button type="button" class="action-btn" style="padding:0.25rem 0.55rem; font-size:0.75rem;" onclick="runScheduleNow(\'' + safeId + '\')" title="Mint and run a task from this template now">Run Now</button>'
                    + '<button type="button" class="action-btn" style="padding:0.25rem 0.55rem; font-size:0.75rem;" onclick="toggleScheduleEnabled(\'' + safeId + '\', ' + (!s.enabled) + ')">' + (s.enabled ? 'Pause' : 'Resume') + '</button>'
                    + '<button type="button" class="action-btn" style="padding:0.25rem 0.55rem; font-size:0.75rem; color:#ef4444;" onclick="deleteScheduleItem(\'' + safeId + '\')" title="Delete schedule">Delete</button>'
                    + '</div>'
                    + '</div>'
                    + '<div class="schedule-item-meta">'
                    + '<span>Next: <strong>' + escapeHtml(nextText) + '</strong></span>'
                    + '<span>Last: ' + escapeHtml(lastText) + lastCode + '</span>'
                    + '<span>Runs: ' + (s.run_count || 0) + '</span>'
                    + '<span>' + (s.auto_start ? 'Auto-queue' : 'Manual start') + ' &bull; ' + (s.skip_if_active ? 'Skip if active' : 'Allow overlap') + '</span>'
                    + '</div>'
                    + '</div>';
            }).join('');
        }

        function openSchedulesModal() {
            const modal = document.getElementById('schedules-modal');
            if (modal) modal.classList.add('open');
            fetchSchedulesBadge().then(() => renderSchedulesList());
        }

        function closeSchedulesModal() {
            const modal = document.getElementById('schedules-modal');
            if (modal) modal.classList.remove('open');
        }

        function runScheduleNow(id) {
            duskyFetch('/api/schedules/' + encodeURIComponent(id) + '/run', { method: 'POST' })
                .then(async r => {
                    const data = await r.json().catch(() => ({}));
                    if (!r.ok) throw new Error(data.error || 'Failed to trigger schedule');
                    return data;
                })
                .then(res => {
                    if (res.minted && res.task_code) {
                        showToast('Minted task ' + res.task_code + (res.queued ? ' and queued for execution' : ''), false);
                    } else {
                        showToast('Schedule trigger skipped (previous task still open)', false);
                    }
                    fetchSchedulesBadge().then(() => renderSchedulesList());
                    refreshBoard();
                })
                .catch(err => showToast(err.message || 'Failed to trigger schedule', true));
        }

        function toggleScheduleEnabled(id, enabled) {
            duskyFetch('/api/schedules/' + encodeURIComponent(id) + '/toggle', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ enabled: !!enabled })
            })
            .then(async r => {
                const data = await r.json().catch(() => ({}));
                if (!r.ok) throw new Error(data.error || 'Failed to update schedule');
                return data;
            })
            .then(() => {
                showToast(enabled ? 'Schedule resumed' : 'Schedule paused', false);
                fetchSchedulesBadge().then(() => renderSchedulesList());
            })
            .catch(err => showToast(err.message || 'Failed to update schedule', true));
        }

        function deleteScheduleItem(id) {
            duskyFetch('/api/schedules/' + encodeURIComponent(id), { method: 'DELETE' })
                .then(async r => {
                    const data = await r.json().catch(() => ({}));
                    if (!r.ok) throw new Error(data.error || 'Failed to delete schedule');
                    return data;
                })
                .then(() => {
                    showToast('Deleted scheduled task', false);
                    fetchSchedulesBadge().then(() => renderSchedulesList());
                })
                .catch(err => showToast(err.message || 'Failed to delete schedule', true));
        }

        hydrateCachedBoard();
        refreshBoard();
        fetchSchedulesBadge();
        setInterval(pollTasksOnly, 5000);
        setInterval(refreshBoardSecondaryMetadata, 30000);
