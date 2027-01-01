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

