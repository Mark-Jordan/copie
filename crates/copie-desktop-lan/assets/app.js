/* The phone client. It speaks the same harness API frames the desktop bridge
   speaks, so a phone is just another attachment: input appears in the desktop
   transcript and desktop replies stream here, with no bespoke sync layer. */
(function () {
  'use strict';

  var TOKEN_KEY = 'copie.token';
  var DEVICE_KEY = 'copie.device';

  var state = {
    token: localStorage.getItem(TOKEN_KEY) || '',
    device: localStorage.getItem(DEVICE_KEY) || '',
    ws: null,
    nextId: 1,
    pending: new Map(),
    projects: [],
    collapsed: new Set(),
    session: null,
    items: [],
    assistant: null,
    thinking: null,
    busy: false,
    status: '',
    reconnectDelay: 500,
    reconnectTimer: null,
    view: 'list',
    files: null,
    filePath: '',
    closed: false
  };

  function $(id) {
    return document.getElementById(id);
  }

  var els = {};

  function cacheElements() {
    [
      'app', 'view', 'title', 'subtitle', 'back', 'files', 'menu', 'banner',
      'composer', 'input', 'send', 'stop', 'gate', 'gate-title', 'gate-text',
      'pair-form', 'code', 'gate-error', 'sheet', 'sheet-title', 'sheet-body',
      'sheet-cancel', 'sheet-confirm', 'lightbox', 'lightbox-image'
    ].forEach(function (id) {
      var key = id.replace(/-([a-z])/g, function (_, ch) {
        return ch.toUpperCase();
      });
      els[key] = $(id);
    });
  }

  // --- small helpers ------------------------------------------------------

  function escapeHtml(text) {
    return String(text).replace(/[&<>"']/g, function (ch) {
      return { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[ch];
    });
  }

  function inlineMarkup(text) {
    var out = escapeHtml(text);
    out = out.replace(/`([^`\n]+)`/g, '<code>$1</code>');
    out = out.replace(/\*\*([^*\n]+)\*\*/g, '<strong>$1</strong>');
    out = out.replace(/(^|[^\w*])\*([^*\n]+)\*(?=$|[^\w*])/g, '$1<em>$2</em>');
    out = out.replace(
      /\[([^\]\n]+)\]\((https?:\/\/[^)\s]+)\)/g,
      '<a href="$2" target="_blank" rel="noreferrer noopener">$1</a>'
    );
    out = out.replace(/^#{1,4} (.*)$/gm, '<strong>$1</strong>');
    out = out.replace(/^\s*[-*] /gm, '\u00b7 ');
    return out.replace(/\n/g, '<br>');
  }

  function renderMarkdown(source) {
    var parts = String(source || '').split('```');
    var html = '';
    for (var index = 0; index < parts.length; index += 1) {
      if (index % 2 === 1) {
        var body = parts[index];
        var newline = body.indexOf('\n');
        if (newline >= 0) body = body.slice(newline + 1);
        html += '<pre><code>' + escapeHtml(body.replace(/\n$/, '')) + '</code></pre>';
      } else {
        html += inlineMarkup(parts[index]);
      }
    }
    return html;
  }

  function bytes(size) {
    if (!size) return '0 B';
    var units = ['B', 'KB', 'MB', 'GB'];
    var value = size;
    var unit = 0;
    while (value >= 1024 && unit < units.length - 1) {
      value /= 1024;
      unit += 1;
    }
    return (unit === 0 ? value : value.toFixed(1)) + ' ' + units[unit];
  }

  function timeAgo(ms) {
    if (!ms) return '';
    var delta = Date.now() - ms;
    if (delta < 60000) return 'now';
    if (delta < 3600000) return Math.floor(delta / 60000) + 'm';
    if (delta < 86400000) return Math.floor(delta / 3600000) + 'h';
    return Math.floor(delta / 86400000) + 'd';
  }

  function tail(path) {
    if (!path) return '';
    var parts = String(path).split(/[\\/]/).filter(Boolean);
    return parts.length ? parts[parts.length - 1] : path;
  }

  function deviceName() {
    var agent = navigator.userAgent || '';
    if (/iPad/i.test(agent)) return 'iPad';
    if (/iPhone/i.test(agent)) return 'iPhone';
    if (/Android/i.test(agent)) return 'Android';
    if (/Macintosh/i.test(agent)) return 'Mac';
    if (/Windows/i.test(agent)) return 'PC';
    return 'Phone';
  }

  function banner(text, kind) {
    if (!text) {
      els.banner.hidden = true;
      els.banner.textContent = '';
      return;
    }
    els.banner.hidden = false;
    els.banner.className = 'banner' + (kind ? ' ' + kind : '');
    els.banner.textContent = text;
  }

  // --- HTTP ---------------------------------------------------------------

  function authHeaders(extra) {
    var headers = { Authorization: 'Bearer ' + state.token };
    if (extra) {
      Object.keys(extra).forEach(function (key) {
        headers[key] = extra[key];
      });
    }
    return headers;
  }

  function httpGet(path) {
    return fetch(path, { headers: authHeaders() }).then(function (response) {
      if (response.status === 401) {
        signOut('This device is no longer paired. Scan the QR code again.');
        throw new Error('unauthorized');
      }
      return response.json().then(function (body) {
        if (!response.ok) throw new Error(body.error || 'Request failed');
        return body;
      });
    });
  }

  function httpPost(path, body) {
    return fetch(path, {
      method: 'POST',
      headers: authHeaders({ 'Content-Type': 'application/json' }),
      body: JSON.stringify(body || {})
    }).then(function (response) {
      if (response.status === 401) {
        signOut('This device is no longer paired. Scan the QR code again.');
        throw new Error('unauthorized');
      }
      return response.json().then(function (payload) {
        if (!response.ok) throw new Error(payload.error || 'Request failed');
        return payload;
      });
    });
  }

  // --- pairing ------------------------------------------------------------

  function showGate(message) {
    els.gate.hidden = false;
    els.app.hidden = true;
    els.gateError.hidden = true;
    els.gateError.textContent = '';
    if (message) {
      els.gateText.textContent = message;
    }
  }

  function signOut(message) {
    localStorage.removeItem(TOKEN_KEY);
    localStorage.removeItem(DEVICE_KEY);
    state.token = '';
    state.device = '';
    disconnect();
    showGate(message || 'Scan the QR code in copie Settings \u2192 LAN access.');
  }

  function pair(code) {
    return fetch('/pair', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ code: code, name: deviceName() })
    })
      .then(function (response) {
        return response.json().then(function (body) {
          if (!response.ok) throw new Error(body.error || 'Pairing failed');
          return body;
        });
      })
      .then(function (body) {
        state.token = body.token;
        state.device = (body.device && body.device.name) || deviceName();
        localStorage.setItem(TOKEN_KEY, state.token);
        localStorage.setItem(DEVICE_KEY, state.device);
        if (location.hash) history.replaceState(null, '', location.pathname);
        enterApp();
      });
  }

  function enterApp() {
    els.gate.hidden = true;
    els.app.hidden = false;
    loadSidebar();
  }

  // --- harness frames over WebSocket -------------------------------------

  function socketUrl() {
    var scheme = location.protocol === 'https:' ? 'wss://' : 'ws://';
    return scheme + location.host + '/ws?t=' + encodeURIComponent(state.token);
  }

  function disconnect() {
    state.closed = true;
    if (state.reconnectTimer) {
      clearTimeout(state.reconnectTimer);
      state.reconnectTimer = null;
    }
    if (state.ws) {
      try {
        state.ws.close();
      } catch (error) {
        /* already gone */
      }
      state.ws = null;
    }
    state.pending.forEach(function (entry) {
      entry.reject(new Error('disconnected'));
    });
    state.pending.clear();
  }

  function connect(sessionId) {
    disconnect();
    state.closed = false;
    var ws = new WebSocket(socketUrl());
    state.ws = ws;

    ws.onopen = function () {
      state.reconnectDelay = 500;
      banner(null);
      request({
        v: 1,
        req: 'hello',
        min_version: 1,
        max_version: 1,
        client: 'copie-web/1'
      })
        .then(function () {
          return request({ v: 1, req: 'attach_session', session_id: sessionId });
        })
        .then(function () {
          return request({ v: 1, req: 'get_history', session_id: sessionId });
        })
        .catch(function (error) {
          banner('Could not open this session: ' + error.message, 'error');
        });
    };

    ws.onmessage = function (event) {
      var frame;
      try {
        frame = JSON.parse(event.data);
      } catch (error) {
        return;
      }
      handleFrame(frame);
    };

    ws.onclose = function () {
      state.ws = null;
      state.pending.forEach(function (entry) {
        entry.reject(new Error('disconnected'));
      });
      state.pending.clear();
      if (state.closed || !state.session) return;
      banner('Reconnecting\u2026', 'error');
      state.reconnectTimer = setTimeout(function () {
        connect(state.session.id);
      }, state.reconnectDelay);
      state.reconnectDelay = Math.min(state.reconnectDelay * 2, 8000);
    };

    ws.onerror = function () {
      /* onclose carries the recovery path */
    };
  }

  function request(payload) {
    if (!state.ws || state.ws.readyState !== WebSocket.OPEN) {
      return Promise.reject(new Error('not connected'));
    }
    var id = state.nextId++;
    payload.id = id;
    if (payload.v === undefined) payload.v = 1;
    return new Promise(function (resolve, reject) {
      state.pending.set(id, { resolve: resolve, reject: reject });
      try {
        state.ws.send(JSON.stringify(payload));
      } catch (error) {
        state.pending.delete(id);
        reject(error);
        return;
      }
      setTimeout(function () {
        if (state.pending.has(id)) {
          state.pending.delete(id);
          reject(new Error('the computer did not answer'));
        }
      }, 20000);
    });
  }

  function handleFrame(frame) {
    if (frame.reply_to && state.pending.has(frame.reply_to)) {
      var entry = state.pending.get(frame.reply_to);
      state.pending.delete(frame.reply_to);
      if (frame.ev === 'error') {
        entry.reject(new Error(frame.message || frame.code || 'error'));
      } else {
        entry.resolve(frame);
      }
      return;
    }
    var ev = frame.ev;
    if (!ev) return;
    switch (ev) {
      case 'history':
        if (Array.isArray(frame.messages)) rebuildHistory(frame.messages, frame.images || []);
        return;
      case 'text_delta':
        appendAssistantText(frame.text || '', frame.message_id || null);
        return;
      case 'text_replace':
        replaceAssistantText(frame.text || '', frame.message_id || null);
        return;
      case 'text_done':
        settleAssistant(frame.message_id || null);
        return;
      case 'reasoning_delta':
        appendThinking(frame.text || '');
        return;
      case 'reasoning_done':
        state.thinking = null;
        return;
      case 'tool_start':
        settleStreams();
        startTool(frame.call_id || '', frame.name || 'tool');
        return;
      case 'tool_input_delta':
        appendToolInput(frame.call_id || '', frame.delta || '');
        return;
      case 'tool_exec':
        return;
      case 'tool_done':
        finishTool(frame.call_id || '', frame.output || '', frame.error || null);
        return;
      case 'tool_output_delta':
        appendToolOutput(frame.call_id || '', frame.delta || '');
        return;
      case 'peer_user_message':
        settleStreams();
        pushUser(frame.content || '');
        return;
      case 'soft_interrupt_injected':
        if (frame.content && frame.display_role === undefined) {
          settleStreams();
          pushUser(frame.content);
        }
        return;
      case 'message_accepted':
        return;
      case 'session_status':
        setBusy((frame.status || 'idle') !== 'idle', frame.status || 'idle');
        return;
      case 'turn_done':
      case 'turn_stopped':
        settleStreams();
        setBusy(false, 'idle');
        return;
      case 'error':
        settleStreams();
        pushNotice(frame.message || 'The agent reported an error', true);
        return;
      case 'permission_request':
        askPermission(frame);
        return;
      case 'side_pane_images':
        (frame.images || []).forEach(function (image) {
          pushImage(image);
        });
        return;
      case 'session_renamed':
        if (state.session && frame.display_title) {
          state.session.title = frame.display_title;
          els.title.textContent = frame.display_title;
        }
        return;
      case 'runtime_info':
      case 'model_info':
        updateSubtitle(frame.model || '', frame.reasoning_effort || '');
        return;
      default:
        return;
    }
  }

  // --- chat rendering -----------------------------------------------------

  function chatContainer() {
    var existing = els.view.querySelector('.chat');
    if (existing) return existing;
    var container = document.createElement('div');
    container.className = 'chat';
    els.view.appendChild(container);
    return container;
  }

  function scrollIfNearBottom() {
    var view = els.view;
    var distance = view.scrollHeight - view.scrollTop - view.clientHeight;
    if (distance < 160) {
      requestAnimationFrame(function () {
        view.scrollTop = view.scrollHeight;
      });
    }
  }

  function appendElement(element) {
    chatContainer().appendChild(element);
    scrollIfNearBottom();
  }

  function removeEmptyState() {
    var empty = els.view.querySelector('.empty');
    if (empty) empty.remove();
  }

  function pushItem(item) {
    state.items.push(item);
    appendElement(item.el);
    return item;
  }

  function pushUser(text) {
    removeEmptyState();
    var el = document.createElement('div');
    el.className = 'msg user';
    el.innerHTML = renderMarkdown(text);
    pushItem({ type: 'user', el: el });
  }

  function pushNotice(text, isError) {
    removeEmptyState();
    var el = document.createElement('div');
    el.className = 'msg notice' + (isError ? ' error' : '');
    el.textContent = text;
    pushItem({ type: 'notice', el: el });
  }

  function pushImage(image) {
    if (!image || !image.data) return;
    removeEmptyState();
    var el = document.createElement('div');
    el.className = 'msg assistant';
    var img = document.createElement('img');
    img.loading = 'lazy';
    img.alt = image.label || 'image';
    img.src = 'data:' + (image.media_type || 'image/png') + ';base64,' + image.data;
    img.addEventListener('click', function () {
      openLightbox(img.src);
    });
    el.appendChild(img);
    pushItem({ type: 'image', el: el });
  }

  function appendAssistantText(text, messageId) {
    if (!state.assistant || state.assistant.mid !== messageId) {
      state.thinking = null;
      removeEmptyState();
      var el = document.createElement('div');
      el.className = 'msg assistant';
      var item = { type: 'assistant', mid: messageId, text: '', el: el };
      pushItem(item);
      state.assistant = { mid: messageId, item: item };
    }
    state.assistant.item.text += text;
    state.assistant.item.el.innerHTML = renderMarkdown(state.assistant.item.text);
    scrollIfNearBottom();
  }

  function findAssistant(messageId) {
    for (var index = state.items.length - 1; index >= 0; index -= 1) {
      var item = state.items[index];
      if (item.type === 'assistant' && item.mid === messageId) return item;
    }
    return null;
  }

  function replaceAssistantText(text, messageId) {
    var item = findAssistant(messageId);
    if (!item) {
      if (!text) return;
      appendAssistantText(text, messageId);
      return;
    }
    if (!text) {
      item.el.remove();
      state.items = state.items.filter(function (candidate) {
        return candidate !== item;
      });
      if (state.assistant && state.assistant.item === item) state.assistant = null;
      return;
    }
    item.text = text;
    item.el.innerHTML = renderMarkdown(text);
  }

  function settleAssistant(messageId) {
    if (state.assistant && (messageId === null || state.assistant.mid === messageId)) {
      state.assistant = null;
    }
  }

  function appendThinking(text) {
    if (!state.thinking) {
      removeEmptyState();
      var el = document.createElement('div');
      el.className = 'thinking';
      var item = { type: 'thinking', text: '', el: el };
      pushItem(item);
      state.thinking = { item: item };
    }
    state.thinking.item.text += text;
    state.thinking.item.el.textContent = state.thinking.item.text;
    scrollIfNearBottom();
  }

  function settleStreams() {
    state.assistant = null;
    state.thinking = null;
  }

  function findTool(callId) {
    for (var index = state.items.length - 1; index >= 0; index -= 1) {
      var item = state.items[index];
      if (item.type === 'tool' && item.callId === callId) return item;
    }
    return null;
  }

  function startTool(callId, name) {
    removeEmptyState();
    var el = document.createElement('div');
    el.className = 'tool';
    var head = document.createElement('button');
    head.className = 'tool-head';
    head.type = 'button';
    var nameEl = document.createElement('span');
    nameEl.className = 'name';
    nameEl.textContent = name;
    var stateEl = document.createElement('span');
    stateEl.className = 'state';
    stateEl.textContent = 'running';
    head.appendChild(nameEl);
    head.appendChild(stateEl);
    var body = document.createElement('div');
    body.className = 'tool-body';
    body.hidden = true;
    head.addEventListener('click', function () {
      body.hidden = !body.hidden;
    });
    el.appendChild(head);
    el.appendChild(body);
    pushItem({ type: 'tool', callId: callId, name: name, input: '', output: '', el: el, body: body, stateEl: stateEl });
  }

  function appendToolInput(callId, delta) {
    var item = findTool(callId);
    if (!item) return;
    item.input += delta;
    item.body.textContent = item.input.slice(0, 8000);
  }

  function appendToolOutput(callId, delta) {
    var item = findTool(callId);
    if (!item) return;
    item.output += delta;
    item.body.textContent = (item.input + '\n\n' + item.output).slice(0, 20000);
  }

  function finishTool(callId, output, error) {
    var item = findTool(callId);
    if (!item) {
      startTool(callId, 'tool');
      item = findTool(callId);
      if (!item) return;
    }
    if (output) item.output = output;
    item.stateEl.textContent = error ? 'failed' : 'done';
    item.body.textContent = (item.input + '\n\n' + item.output).slice(0, 20000).trim();
    if (error) item.body.textContent += '\n\n' + error;
    if (!item.body.textContent.trim()) item.body.hidden = true;
  }

  function rebuildHistory(messages, images) {
    state.items = [];
    settleStreams();
    els.view.innerHTML = '';
    var container = document.createElement('div');
    container.className = 'chat';
    els.view.appendChild(container);

    var byPrompt = {};
    var byTool = {};
    images.forEach(function (image) {
      if (!image || !image.anchor) return;
      if (image.anchor.kind === 'user_prompt') {
        (byPrompt[image.anchor.ordinal] = byPrompt[image.anchor.ordinal] || []).push(image);
      } else if (image.anchor.kind === 'tool_call') {
        (byTool[image.anchor.id] = byTool[image.anchor.id] || []).push(image);
      }
    });

    var promptIndex = 0;
    var pendingTool = null;

    messages.forEach(function (message) {
      var role = message.role || '';
      var content = message.content || '';
      if (role === 'user') {
        pushUser(content);
        (byPrompt[promptIndex] || []).forEach(pushImage);
        promptIndex += 1;
        return;
      }
      if (role === 'tool') {
        var tool = message.tool || {};
        var callId = tool.id || 'tool-' + promptIndex;
        startTool(callId, tool.name || 'tool');
        var item = findTool(callId);
        if (item) {
          if (tool.input !== undefined && tool.input !== null) {
            item.input = typeof tool.input === 'string' ? tool.input : JSON.stringify(tool.input, null, 2);
          }
          item.output = content;
          item.stateEl.textContent = 'done';
          item.body.textContent = (item.input + '\n\n' + item.output).slice(0, 20000).trim();
          item.body.hidden = !item.body.textContent;
        }
        (byTool[callId] || []).forEach(pushImage);
        pendingTool = null;
        return;
      }
      if (role === 'assistant') {
        if (!content.trim()) return;
        removeEmptyState();
        var el = document.createElement('div');
        el.className = 'msg assistant';
        el.innerHTML = renderMarkdown(content);
        pushItem({ type: 'assistant', mid: null, text: content, el: el });
        return;
      }
      if (content.trim()) pushNotice(content, false);
    });

    if (!state.items.length) {
      var empty = document.createElement('div');
      empty.className = 'empty';
      empty.textContent = 'No messages yet. Say something to start.';
      els.view.appendChild(empty);
    }
    requestAnimationFrame(function () {
      els.view.scrollTop = els.view.scrollHeight;
    });
  }

  function setBusy(busy, status) {
    state.busy = busy;
    state.status = status;
    if (els.send) els.send.hidden = busy;
    if (els.stop) els.stop.hidden = !busy;
    if (state.session) {
      els.subtitle.textContent = subtitleText(status);
    }
  }

  function subtitleText(status) {
    if (!state.session) return '';
    var working = state.session.workingDir ? tail(state.session.workingDir) : '';
    if (status && status !== 'idle') return status.replace(/_/g, ' ') + (working ? ' \u00b7 ' + working : '');
    return working || 'idle';
  }

  function updateSubtitle(model, effort) {
    if (!state.session) return;
    var parts = [];
    if (model) parts.push(model);
    if (effort) parts.push(effort);
    if (parts.length) els.subtitle.textContent = parts.join(' \u00b7 ');
  }

  // --- session list -------------------------------------------------------

  function loadSidebar() {
    state.view = 'list';
    state.session = null;
    state.closed = true;
    disconnect();
    els.composer.hidden = true;
    els.back.hidden = true;
    els.files.hidden = true;
    els.menu.hidden = true;
    els.title.textContent = 'Sessions';
    els.subtitle.textContent = state.device || '';
    els.view.className = 'view';
    els.view.innerHTML = '<div class="empty"><span class="spinner"></span></div>';
    return httpGet('/api/sidebar')
      .then(function (body) {
        state.projects = body.projects || [];
        renderSidebar();
      })
      .catch(function (error) {
        els.view.innerHTML = '';
        var empty = document.createElement('div');
        empty.className = 'empty';
        empty.textContent = error.message;
        els.view.appendChild(empty);
      });
  }

  function renderSidebar() {
    els.view.innerHTML = '';
    if (!state.projects.length) {
      var empty = document.createElement('div');
      empty.className = 'empty';
      empty.textContent =
        'No sessions on the computer yet. Open copie and start one, then refresh.';
      els.view.appendChild(empty);
      return;
    }
    state.projects.forEach(function (project) {
      var group = document.createElement('div');
      group.className = 'group';
      var collapsed = state.collapsed.has(project.key);
      var header = document.createElement('button');
      header.type = 'button';
      header.className = 'group-header';
      var name = document.createElement('span');
      name.className = 'name';
      name.textContent = project.label || 'Other';
      var path = document.createElement('span');
      path.className = 'path';
      path.textContent = project.location || '';
      var count = document.createElement('span');
      count.className = 'count';
      count.textContent = collapsed
        ? String(project.sessions.length)
        : '\u2013';
      header.appendChild(name);
      header.appendChild(path);
      header.appendChild(count);
      header.addEventListener('click', function () {
        if (collapsed) state.collapsed.delete(project.key);
        else state.collapsed.add(project.key);
        renderSidebar();
      });
      group.appendChild(header);
      if (!collapsed) {
        project.sessions.forEach(function (session) {
          group.appendChild(sessionRow(session));
        });
      }
      els.view.appendChild(group);
    });
  }

  function sessionRow(session) {
    var row = document.createElement('div');
    row.className = 'row';
    var main = document.createElement('div');
    main.className = 'row-main';
    var title = document.createElement('span');
    title.className = 'row-title';
    title.textContent = session.title || 'Untitled';
    var meta = document.createElement('span');
    meta.className = 'row-meta';
    var bits = [];
    if (session.status && session.status !== 'idle') bits.push(session.status.replace(/_/g, ' '));
    if (session.working_dir) bits.push(tail(session.working_dir));
    if (session.updated_at_ms) bits.push(timeAgo(session.updated_at_ms));
    meta.textContent = bits.join(' \u00b7 ');
    main.appendChild(title);
    main.appendChild(meta);

    var badge = null;
    if (session.status && session.status !== 'idle') {
      badge = document.createElement('span');
      badge.className = 'badge busy';
      badge.textContent = 'running';
    } else if (session.user_connected) {
      badge = document.createElement('span');
      badge.className = 'badge live';
      badge.textContent = 'desktop';
    } else if (session.saved) {
      badge = document.createElement('span');
      badge.className = 'badge';
      badge.textContent = 'pinned';
    }

    var more = document.createElement('button');
    more.className = 'row-more';
    more.type = 'button';
    more.textContent = '\u22ef';
    more.setAttribute('aria-label', 'Session actions');
    more.addEventListener('click', function (event) {
      event.stopPropagation();
      openSessionSheet(session);
    });

    row.appendChild(main);
    if (badge) row.appendChild(badge);
    row.appendChild(more);
    row.addEventListener('click', function () {
      openSession(session);
    });
    return row;
  }

  function openSessionSheet(session) {
    var actions = [
      { label: 'Open', run: function () { openSession(session); } },
      {
        label: 'Files and images',
        run: function () {
          openSession(session);
          setTimeout(function () { openFiles(session.id, ''); }, 400);
        }
      },
      {
        label: session.saved ? 'Unpin from sidebar' : 'Pin to sidebar',
        run: function () {
          request({ v: 1, req: 'set_session_saved', session_id: session.session_id, saved: !session.saved })
            .then(function () { return loadSidebar(); })
            .catch(function (error) { banner(error.message, 'error'); });
        }
      },
      {
        label: 'Rename',
        run: function () {
          askText('Rename session', session.title || '', function (value) {
            request({ v: 1, req: 'rename_session', session_id: session.session_id, title: value })
              .then(function () { return loadSidebar(); })
              .catch(function (error) { banner(error.message, 'error'); });
          });
        }
      },
      {
        label: 'Remove from sidebar',
        danger: true,
        run: function () {
          confirmSheet('Remove session?', 'It leaves the sidebar on the computer and this phone. The transcript stays on disk.', 'Remove', function () {
            httpPost('/api/session/remove', { ids: [session.session_id] })
              .then(function () { return loadSidebar(); })
              .catch(function (error) { banner(error.message, 'error'); });
          });
        }
      }
    ];
    openSheet(session.title || 'Session', actions);
  }

  // --- one session --------------------------------------------------------

  function openSession(session) {
    state.session = {
      id: session.session_id,
      title: session.title || 'Untitled',
      workingDir: session.working_dir || ''
    };
    state.view = 'chat';
    state.items = [];
    settleStreams();
    els.app.hidden = false;
    els.composer.hidden = false;
    els.back.hidden = false;
    els.files.hidden = false;
    els.menu.hidden = false;
    els.title.textContent = state.session.title;
    els.subtitle.textContent = subtitleText(session.status || 'idle');
    els.view.className = 'view chat';
    els.view.innerHTML = '<div class="empty"><span class="spinner"></span></div>';
    setBusy((session.status || 'idle') !== 'idle', session.status || 'idle');
    connect(state.session.id);
  }

  function sendMessage() {
    var text = els.input.value.trim();
    if (!text || !state.session) return;
    els.input.value = '';
    autosize();
    pushUser(text);
    var clientId = 'web-' + Date.now();
    var payload = state.busy
      ? {
          v: 1,
          req: 'soft_interrupt',
          session_id: state.session.id,
          content: text,
          urgent: true,
          client_id: clientId
        }
      : {
          v: 1,
          req: 'send_message',
          session_id: state.session.id,
          content: text
        };
    request(payload).catch(function (error) {
      pushNotice('Could not send: ' + error.message, true);
    });
  }

  function stopTurn() {
    if (!state.session) return;
    request({ v: 1, req: 'cancel', session_id: state.session.id }).catch(function (error) {
      banner(error.message, 'error');
    });
  }

  function askPermission(frame) {
    openSheet('Permission needed', [
      {
        label: 'Allow once',
        run: function () { respondPermission(frame, 'allow'); }
      },
      {
        label: 'Always allow',
        run: function () { respondPermission(frame, 'allow_always'); }
      },
      {
        label: 'Deny',
        danger: true,
        run: function () { respondPermission(frame, 'deny'); }
      }
    ], frame.tool_name + ': ' + frame.description);
  }

  function respondPermission(frame, decision) {
    request({
      v: 1,
      req: 'permission_response',
      session_id: frame.session_id,
      request_id: frame.request_id,
      decision: decision
    }).catch(function (error) {
      banner(error.message, 'error');
    });
  }

  // --- files --------------------------------------------------------------

  function openFiles(sessionId, path) {
    state.view = 'files';
    state.files = { sessionId: sessionId };
    state.filePath = path || '';
    els.composer.hidden = true;
    els.files.hidden = true;
    els.menu.hidden = true;
    els.back.hidden = false;
    els.title.textContent = 'Files';
    els.subtitle.textContent = tail(path) || 'session folder';
    els.view.className = 'view';
    els.view.innerHTML = '<div class="empty"><span class="spinner"></span></div>';
    loadFiles(path || '');
  }

  function loadFiles(path) {
    state.filePath = path;
    var query =
      '/api/files?session=' +
      encodeURIComponent(state.files.sessionId) +
      '&path=' +
      encodeURIComponent(path || '');
    httpGet(query)
      .then(function (body) {
        renderFiles(body.entries || [], path, body.root || '');
      })
      .catch(function (error) {
        els.view.innerHTML = '';
        var empty = document.createElement('div');
        empty.className = 'empty';
        empty.textContent = error.message;
        els.view.appendChild(empty);
      });
  }

  function renderFiles(entries, path, root) {
    els.view.innerHTML = '';
    var crumbs = document.createElement('div');
    crumbs.className = 'crumbs';
    var segments = path ? path.split('/') : [];
    var rootButton = document.createElement('button');
    rootButton.type = 'button';
    rootButton.textContent = tail(root) || 'root';
    rootButton.addEventListener('click', function () { loadFiles(''); });
    crumbs.appendChild(rootButton);
    segments.forEach(function (segment, index) {
      var button = document.createElement('button');
      button.type = 'button';
      button.textContent = segment;
      var target = segments.slice(0, index + 1).join('/');
      button.addEventListener('click', function () { loadFiles(target); });
      crumbs.appendChild(button);
    });
    els.view.appendChild(crumbs);

    if (path) {
      var up = document.createElement('div');
      up.className = 'file-row';
      up.innerHTML = '<span class="kind">..</span><span class="meta"><span>Parent folder</span></span>';
      up.addEventListener('click', function () {
        loadFiles(segments.slice(0, -1).join('/'));
      });
      els.view.appendChild(up);
    }

    if (!entries.length) {
      var empty = document.createElement('div');
      empty.className = 'empty';
      empty.textContent = 'This folder is empty.';
      els.view.appendChild(empty);
      return;
    }

    var images = entries.filter(function (entry) { return entry.kind === 'image'; });

    entries.forEach(function (entry) {
      var row = document.createElement('div');
      row.className = 'file-row';
      var kind = document.createElement('span');
      kind.className = 'kind';
      kind.textContent = entry.dir ? 'dir' : entry.kind === 'image' ? 'img' : entry.kind === 'text' ? 'txt' : 'bin';
      var meta = document.createElement('span');
      meta.className = 'meta';
      var name = document.createElement('span');
      name.textContent = entry.name;
      var size = document.createElement('small');
      size.textContent = entry.dir ? 'folder' : bytes(entry.size);
      meta.appendChild(name);
      meta.appendChild(size);
      row.appendChild(kind);
      row.appendChild(meta);
      row.addEventListener('click', function () {
        if (entry.dir) {
          loadFiles(entry.path);
        } else if (entry.kind === 'image') {
          openLightbox(imageUrl(entry.path));
        } else if (entry.kind === 'text') {
          openFile(entry.path);
        } else {
          banner('That file cannot be previewed on this device.', 'error');
        }
      });
      els.view.appendChild(row);
    });

    if (images.length) {
      var grid = document.createElement('div');
      grid.className = 'file-images';
      images.forEach(function (entry) {
        var button = document.createElement('button');
        button.type = 'button';
        var img = document.createElement('img');
        img.loading = 'lazy';
        img.alt = entry.name;
        img.src = imageUrl(entry.path);
        button.appendChild(img);
        button.addEventListener('click', function () { openLightbox(imageUrl(entry.path)); });
        grid.appendChild(button);
      });
      els.view.appendChild(grid);
    }
  }

  function imageUrl(path) {
    return (
      '/api/image?session=' +
      encodeURIComponent(state.files.sessionId) +
      '&path=' +
      encodeURIComponent(path) +
      '&t=' +
      encodeURIComponent(state.token)
    );
  }

  function openFile(path) {
    state.view = 'file';
    els.title.textContent = tail(path);
    els.subtitle.textContent = path;
    els.view.innerHTML = '<div class="empty"><span class="spinner"></span></div>';
    var query =
      '/api/file?session=' +
      encodeURIComponent(state.files.sessionId) +
      '&path=' +
      encodeURIComponent(path);
    httpGet(query)
      .then(function (body) {
        els.view.innerHTML = '';
        var pre = document.createElement('pre');
        pre.className = 'file-view';
        pre.textContent = body.text || '';
        els.view.appendChild(pre);
        if (body.truncated) {
          var note = document.createElement('div');
          note.className = 'empty';
          note.textContent = 'Preview truncated. Open the file on the computer for the rest.';
          els.view.appendChild(note);
        }
      })
      .catch(function (error) {
        els.view.innerHTML = '';
        var empty = document.createElement('div');
        empty.className = 'empty';
        empty.textContent = error.message;
        els.view.appendChild(empty);
      });
  }

  // --- sheets and lightbox ------------------------------------------------

  var sheetConfirm = null;

  function openSheet(title, actions, detail) {
    els.sheetTitle.textContent = title;
    els.sheetBody.innerHTML = '';
    if (detail) {
      var note = document.createElement('p');
      note.className = 'dim';
      note.style.margin = '0 0 8px';
      note.textContent = detail;
      els.sheetBody.appendChild(note);
    }
    actions.forEach(function (action) {
      var button = document.createElement('button');
      button.type = 'button';
      if (action.danger) button.className = 'danger';
      button.textContent = action.label;
      button.addEventListener('click', function () {
        closeSheet();
        action.run();
      });
      els.sheetBody.appendChild(button);
    });
    els.sheetConfirm.hidden = true;
    els.sheet.hidden = false;
  }

  function askText(title, value, onConfirm) {
    els.sheetTitle.textContent = title;
    els.sheetBody.innerHTML = '';
    var input = document.createElement('input');
    input.type = 'text';
    input.value = value || '';
    input.style.cssText =
      'min-height:46px;padding:0 16px;border-radius:999px;border:1px solid var(--border);background:var(--bg);font-size:16px;';
    els.sheetBody.appendChild(input);
    els.sheetConfirm.hidden = false;
    els.sheetConfirm.className = 'pill accent';
    els.sheetConfirm.textContent = 'Save';
    sheetConfirm = function () {
      onConfirm(input.value.trim());
    };
    els.sheet.hidden = false;
    setTimeout(function () { input.focus(); }, 50);
  }

  function confirmSheet(title, detail, label, onConfirm) {
    els.sheetTitle.textContent = title;
    els.sheetBody.innerHTML = '';
    var note = document.createElement('p');
    note.className = 'dim';
    note.style.margin = '0';
    note.textContent = detail;
    els.sheetBody.appendChild(note);
    els.sheetConfirm.hidden = false;
    els.sheetConfirm.className = 'pill danger';
    els.sheetConfirm.textContent = label;
    sheetConfirm = onConfirm;
    els.sheet.hidden = false;
  }

  function closeSheet() {
    els.sheet.hidden = true;
    sheetConfirm = null;
  }

  function openLightbox(src) {
    els.lightboxImage.src = src;
    els.lightbox.hidden = false;
  }

  // --- wiring -------------------------------------------------------------

  function autosize() {
    var input = els.input;
    input.style.height = 'auto';
    input.style.height = Math.min(input.scrollHeight, 160) + 'px';
  }

  function goBack() {
    if (state.view === 'file') {
      state.view = 'files';
      els.title.textContent = 'Files';
      loadFiles(state.filePath);
      return;
    }
    if (state.view === 'files') {
      if (state.session) {
        state.view = 'chat';
        els.title.textContent = state.session.title;
        els.subtitle.textContent = subtitleText(state.status);
        els.composer.hidden = false;
        els.files.hidden = false;
        els.menu.hidden = false;
        els.view.className = 'view chat';
        els.view.innerHTML = '';
        state.items.forEach(function (item) {
          els.view.appendChild(item.el);
        });
        return;
      }
      loadSidebar();
      return;
    }
    loadSidebar();
  }

  function bind() {
    els.pairForm.addEventListener('submit', function (event) {
      event.preventDefault();
      var code = els.code.value.trim();
      if (!code) return;
      els.gateError.hidden = true;
      pair(code).catch(function (error) {
        els.gateError.hidden = false;
        els.gateError.textContent = error.message;
      });
    });

    els.composer.addEventListener('submit', function (event) {
      event.preventDefault();
      sendMessage();
    });

    els.input.addEventListener('input', autosize);
    els.input.addEventListener('keydown', function (event) {
      if (event.key === 'Enter' && (event.metaKey || event.ctrlKey)) {
        event.preventDefault();
        sendMessage();
      }
    });

    els.stop.addEventListener('click', stopTurn);
    els.back.addEventListener('click', goBack);

    els.files.addEventListener('click', function () {
      if (state.session) openFiles(state.session.id, '');
    });

    els.menu.addEventListener('click', function () {
      if (!state.session) {
        loadSidebar();
        return;
      }
      openSheet(state.session.title || 'Session', [
        { label: 'Refresh', run: function () { connect(state.session.id); } },
        { label: 'Files and images', run: function () { openFiles(state.session.id, ''); } },
        {
          label: 'Sessions',
          run: function () { loadSidebar(); }
        }
      ]);
    });

    els.sheetCancel.addEventListener('click', closeSheet);
    els.sheetConfirm.addEventListener('click', function () {
      var run = sheetConfirm;
      closeSheet();
      if (run) run();
    });
    els.sheet.addEventListener('click', function (event) {
      if (event.target === els.sheet) closeSheet();
    });
    els.lightbox.addEventListener('click', function () {
      els.lightbox.hidden = true;
      els.lightboxImage.src = '';
    });

    document.addEventListener('visibilitychange', function () {
      if (document.visibilityState === 'visible' && state.view === 'list' && state.token) {
        loadSidebar();
      }
    });
  }

  function start() {
    cacheElements();
    bind();
    var match = /(?:^#|&)pair=([A-Za-z0-9]+)/.exec(location.hash || '');
    if (state.token) {
      enterApp();
      return;
    }
    showGate('Scan the QR code in copie Settings \u2192 LAN access.');
    if (match) {
      els.code.value = match[1];
      pair(match[1]).catch(function (error) {
        els.gateError.hidden = false;
        els.gateError.textContent = error.message;
      });
    }
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', start);
  } else {
    start();
  }
})();
