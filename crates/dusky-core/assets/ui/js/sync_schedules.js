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
