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

