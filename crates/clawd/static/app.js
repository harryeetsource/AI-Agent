const messagesEl = document.getElementById('messages');
const composer = document.getElementById('composer');
const promptEl = document.getElementById('prompt');
const sendButton = document.getElementById('send-button');
const clearChatButton = document.getElementById('clear-chat');
const insertTemplateButton = document.getElementById('insert-template');
const daemonStatusEl = document.getElementById('daemon-status');
const runnerStatusEl = document.getElementById('runner-status');
const activityEl = document.getElementById('activity');
const messageTemplate = document.getElementById('message-template');
const wrapCodeCheckbox = document.getElementById('wrap-code');

const imageControls = document.getElementById('image-controls');
const imageMode = document.getElementById('image-mode');
const imageUpload = document.getElementById('image-upload');
const imageReferences = document.getElementById('image-references');
const imageLibrary = document.getElementById('image-library');
const imageStatus = document.getElementById('image-status');
const imageSettings = document.getElementById('image-settings');
const imageIdPattern = /^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$/i;
const selectedReferences = [];
let imageFeaturesEnabled = false;
let visionEnabled = false;
let imageUploading = false;

async function jsonResponse(response) {
  let data;
  try { data = await response.json(); } catch (_) { throw new Error(`HTTP ${response.status}`); }
  if (!response.ok) throw new Error(data.error || `HTTP ${response.status}`);
  return data;
}

function renderReferences() {
  imageReferences.replaceChildren();
  for (const id of selectedReferences) {
    const button = document.createElement('button');
    button.type = 'button';
    button.className = 'reference-tile';
    button.title = 'Remove reference';
    const img = document.createElement('img');
    img.src = '/images/' + id;
    img.alt = 'Selected image';
    button.append(img, document.createTextNode('Remove ×'));
    button.addEventListener('click', () => {
      selectedReferences.splice(selectedReferences.indexOf(id), 1);
      renderReferences();
    });
    imageReferences.appendChild(button);
  }
}

function selectReference(id) {
  if (!imageFeaturesEnabled || sendButton.disabled || !imageIdPattern.test(id)) return;
  if (selectedReferences.includes(id)) return;
  if (selectedReferences.length === 3) {
    imageStatus.textContent = 'Select at most three reference images.';
    return;
  }
  selectedReferences.push(id);
  renderReferences();
  if (imageMode.value === 'generate') imageMode.value = 'edit';
  updateImageMode();
}

function updateImageMode() {
  imageSettings.hidden = !['generate','edit'].includes(imageMode.value);
  imageStatus.textContent = imageMode.value === 'inspect' && !visionEnabled
    ? 'Vision requires the matching multimodal projector.' : '';
}

async function loadImageLibrary() {
  if (!imageFeaturesEnabled) return;
  try {
    const data = await jsonResponse(await fetch('/image-library'));
    imageLibrary.replaceChildren();
    for (const id of data.images || []) {
      if (typeof id !== 'string' || !imageIdPattern.test(id)) continue;
      const button = document.createElement('button');
      button.type = 'button';
      button.className = 'library-tile';
      button.title = 'Use as image reference';
      const img = document.createElement('img');
      img.src = '/images/' + id;
      img.alt = 'Local image';
      img.loading = 'lazy';
      button.appendChild(img);
      button.addEventListener('click', () => selectReference(id));
      imageLibrary.appendChild(button);
    }
  } catch (error) { imageStatus.textContent = error.message; }
}

async function normalizeUpload(file) {
  if (!['image/png','image/jpeg','image/webp'].includes(file.type)) throw new Error('Choose PNG, JPEG or WebP.');
  if (file.size > 32 * 1024 * 1024) throw new Error('Source image exceeds 32 MiB.');
  const bitmap = await createImageBitmap(file);
  try {
    const scale = Math.min(1, 1536 / bitmap.width, 1536 / bitmap.height,
      Math.sqrt(1572864 / (bitmap.width * bitmap.height)));
    const canvas = document.createElement('canvas');
    canvas.width = Math.max(1, Math.floor(bitmap.width * scale));
    canvas.height = Math.max(1, Math.floor(bitmap.height * scale));
    canvas.getContext('2d').drawImage(bitmap, 0, 0, canvas.width, canvas.height);
    return await new Promise((resolve, reject) => canvas.toBlob(blob =>
      blob ? resolve(blob) : reject(new Error('Could not encode PNG')), 'image/png'));
  } finally { bitmap.close(); }
}

imageUpload.addEventListener('change', async () => {
  if (imageUploading || sendButton.disabled) return;
  imageUploading = true;
  sendButton.disabled = true;
  try {
    const files = [...imageUpload.files];
    if (files.length + selectedReferences.length > 3) throw new Error('Select at most three reference images.');
    for (const file of files) {
      imageStatus.textContent = 'Uploading ' + file.name;
      const blob = await normalizeUpload(file);
      if (blob.size > 12 * 1024 * 1024) throw new Error('Converted PNG exceeds 12 MiB.');
      const data = await jsonResponse(await fetch('/images/upload', {
        method:'POST', headers:{'Content-Type':'image/png'}, body:blob
      }));
      if (!imageIdPattern.test(data.image_id)) throw new Error('Invalid upload response.');
      selectedReferences.push(data.image_id);
      renderReferences();
    }
    if (imageMode.value === 'generate') imageMode.value = 'edit';
    updateImageMode();
    await loadImageLibrary();
  } catch (error) { imageStatus.textContent = error.message; }
  finally { imageUploading = false; sendButton.disabled = false; imageUpload.value = ''; }
});
imageMode.addEventListener('change', updateImageMode);
document.getElementById('refresh-images').addEventListener('click', loadImageLibrary);
messagesEl.addEventListener('click', event => {
  const img = event.target.closest?.('img.generated-image');
  if (img) {
    const id = (img.getAttribute('src') || '').slice('/images/'.length);
    selectReference(id);
  }
});

const MAX_RECENT_MESSAGES = 10;
const SUMMARY_TRIGGER_MESSAGES = 14;

const state = {
  messages: [],
  wrapCode: true,
  conversationSummary: '',
};

function formatClockTimestamp(date = new Date()) {
  return date.toLocaleTimeString([], {
    hour: 'numeric',
    minute: '2-digit',
    second: '2-digit',
  });
}

function formatDurationMs(durationMs) {
  const totalSeconds = Math.max(0, Math.round(durationMs / 1000));
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;

  if (minutes > 0) {
    return `thought for ${minutes}m ${seconds}s`;
  }
  return `thought for ${seconds}s`;
}

function formatTimestamp(date = new Date(), durationMs = null) {
  const base = formatClockTimestamp(date);
  if (durationMs == null) {
    return base;
  }
  return `${base} · ${formatDurationMs(durationMs)}`;
}

function cloneMessageCard(role, timestamp = new Date(), durationMs = null) {
  const fragment = messageTemplate.content.cloneNode(true);
  const card = fragment.querySelector('.message-card');
  card.dataset.role = role;
  card.classList.add(`role-${role}`);
  card.querySelector('.message-role').textContent = role === 'user' ? 'You' : 'Assistant';
  card.querySelector('.message-time').textContent = formatTimestamp(timestamp, durationMs);
  return card;
}

function escapeHtml(value) {
  return String(value)
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
    .replaceAll("'", '&#39;');
}

function renderInline(text) {
  let html = escapeHtml(text);
  html = html.replace(/`([^`]+)`/g, '<code class="inline-code">$1</code>');
  // Only render the daemon's restricted, same-origin image artifact URLs.
  html = html.replace(/!\[Generated image\]\(\/images\/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\)/gi,
    (_, id) => `<a class="generated-image-link" href="/images/${id}" target="_blank" rel="noopener"><img class="generated-image" src="/images/${id}" alt="Generated image" loading="lazy"></a>`);
  return html.replace(/\n/g, '<br>');
}

function splitFencedBlocks(source) {
  const text = String(source ?? '');
  const blocks = [];
  let lastIndex = 0;
  const regex = /```([A-Za-z0-9_+\-#.]+)?\n([\s\S]*?)```/g;
  let match;

  while ((match = regex.exec(text)) !== null) {
    if (match.index > lastIndex) {
      blocks.push({ type: 'text', value: text.slice(lastIndex, match.index) });
    }
    blocks.push({
      type: 'code',
      lang: (match[1] || '').trim(),
      value: match[2].replace(/\n$/, ''),
    });
    lastIndex = regex.lastIndex;
  }

  if (lastIndex < text.length) {
    blocks.push({ type: 'text', value: text.slice(lastIndex) });
  }

  return blocks;
}

function renderMarkdownish(text) {
  const blocks = splitFencedBlocks(text);
  const html = [];

  for (const block of blocks) {
    if (block.type === 'code') {
      const lang = block.lang || 'code';
      html.push(`
        <div class="code-block ${state.wrapCode ? 'wrap' : 'scroll'}">
          <div class="code-toolbar">
            <span class="code-lang">${escapeHtml(lang)}</span>
            <button type="button" class="copy-code secondary small">Copy code</button>
          </div>
          <pre><code>${escapeHtml(block.value)}</code></pre>
        </div>
      `);
      continue;
    }

    const paragraphs = block.value
      .split(/\n{2,}/)
      .map((p) => p.trim())
      .filter(Boolean)
      .map((p) => `<p>${renderInline(p)}</p>`)
      .join('');

    if (paragraphs) {
      html.push(paragraphs);
    }
  }

  return html.join('') || '<p></p>';
}

function wireCodeButtons(body) {
  for (const button of body.querySelectorAll('.copy-code')) {
    button.addEventListener('click', async () => {
      const code = button.closest('.code-block')?.querySelector('code')?.textContent ?? '';
      await navigator.clipboard.writeText(code);
      const original = button.textContent;
      button.textContent = 'Copied';
      setTimeout(() => { button.textContent = original; }, 1200);
    });
  }
}

function buildFeedbackBar(message) {
  if (
    message.role !== 'assistant' ||
    message.feedbackSubmitted ||
    message.responseComplete !== true ||
    message.isError === true
  ) {
    return '';
  }

  return `
    <div class="feedback-bar">
      <span class="feedback-label">Was this helpful?</span>
      <button type="button" class="feedback-btn" data-feedback="up" title="Helpful">👍</button>
      <button type="button" class="feedback-btn" data-feedback="down" title="Not helpful">👎</button>
    </div>
    <div class="feedback-note hidden">
      <textarea class="feedback-note-input" rows="3" placeholder="What was wrong or missing?"></textarea>
      <div class="feedback-note-actions">
        <button type="button" class="feedback-send-note secondary small">Send</button>
        <button type="button" class="feedback-skip-note secondary small">Skip note</button>
        <button type="button" class="feedback-cancel-note secondary small">Cancel</button>
      </div>
    </div>
  `;
}

async function submitFeedback(message, helpful, note = '') {
  const payload = {
    prompt: message.promptText ?? '',
    response: message.text ?? '',
    repo_path: message.repoPath ?? null,
    files_reviewed: message.filesReviewed ?? [],
    helpful,
    note: note.trim(),
    duration_ms: message.durationMs ?? null,
  };

  const response = await fetch('/feedback', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload),
  });

  const body = await response.json().catch(() => ({}));
  if (!response.ok) {
    throw new Error(body.error || `HTTP ${response.status}`);
  }
}

function wireFeedback(card, message) {
  const bar = card.querySelector('.feedback-bar');
  if (!bar) return;

  const noteWrap = card.querySelector('.feedback-note');
  const noteInput = card.querySelector('.feedback-note-input');
  const upBtn = card.querySelector('[data-feedback="up"]');
  const downBtn = card.querySelector('[data-feedback="down"]');
  const sendNoteBtn = card.querySelector('.feedback-send-note');
  const skipNoteBtn = card.querySelector('.feedback-skip-note');
  const cancelNoteBtn = card.querySelector('.feedback-cancel-note');

  const setButtonsDisabled = (disabled) => {
    if (upBtn) upBtn.disabled = disabled;
    if (downBtn) downBtn.disabled = disabled;
    if (sendNoteBtn) sendNoteBtn.disabled = disabled;
    if (skipNoteBtn) skipNoteBtn.disabled = disabled;
    if (cancelNoteBtn) cancelNoteBtn.disabled = disabled;
    if (noteInput) noteInput.disabled = disabled;
  };

  const markSubmitted = (label) => {
    if (bar) {
      bar.innerHTML = `<span class="feedback-saved">${escapeHtml(label)}</span>`;
    }
    if (noteWrap) {
      noteWrap.classList.add('hidden');
    }
    message.feedbackSubmitted = true;
  };

  upBtn?.addEventListener('click', async () => {
    setButtonsDisabled(true);
    try {
      await submitFeedback(message, true, '');
      markSubmitted('Saved feedback: helpful');
    } catch (error) {
      setButtonsDisabled(false);
      alert(`Feedback failed: ${error.message}`);
    }
  });

  downBtn?.addEventListener('click', () => {
    if (noteWrap) noteWrap.classList.remove('hidden');
    if (noteInput) noteInput.focus();
  });

  sendNoteBtn?.addEventListener('click', async () => {
    setButtonsDisabled(true);
    try {
      await submitFeedback(message, false, noteInput?.value || '');
      markSubmitted('Saved feedback: not helpful');
    } catch (error) {
      setButtonsDisabled(false);
      alert(`Feedback failed: ${error.message}`);
    }
  });

  skipNoteBtn?.addEventListener('click', async () => {
    setButtonsDisabled(true);
    try {
      await submitFeedback(message, false, '');
      markSubmitted('Saved feedback: not helpful');
    } catch (error) {
      setButtonsDisabled(false);
      alert(`Feedback failed: ${error.message}`);
    }
  });

  cancelNoteBtn?.addEventListener('click', () => {
    if (noteWrap) noteWrap.classList.add('hidden');
  });
}

function createMessageCard(
  role,
  content = '',
  rawForCopy = content,
  extraClass = '',
  timestamp = new Date(),
  durationMs = null,
  messageMeta = null
) {
  const card = cloneMessageCard(role, timestamp, durationMs);
  const body = card.querySelector('.message-body');
  const copyButton = card.querySelector('.copy-message');
  const timeEl = card.querySelector('.message-time');

  if (extraClass) {
    card.classList.add(extraClass);
  }

  const update = (nextContent, nextRaw = nextContent) => {
    const feedbackHtml = messageMeta ? buildFeedbackBar(messageMeta) : '';
    body.innerHTML = `${renderMarkdownish(nextContent)}${feedbackHtml}`;
    wireCodeButtons(body);
    if (messageMeta) {
      wireFeedback(card, messageMeta);
    }
    copyButton.onclick = async () => {
      await navigator.clipboard.writeText(String(nextRaw ?? ''));
      const original = copyButton.textContent;
      copyButton.textContent = 'Copied';
      setTimeout(() => { copyButton.textContent = original; }, 1200);
    };
    messagesEl.scrollTop = messagesEl.scrollHeight;
  };

  const setTimestamp = (date = new Date(), durationMsValue = null) => {
    timeEl.textContent = formatTimestamp(date, durationMsValue);
  };

  update(content, rawForCopy);
  messagesEl.appendChild(card);
  messagesEl.scrollTop = messagesEl.scrollHeight;

  return { card, update, setTimestamp };
}

function appendMessage(
  role,
  content,
  rawForCopy = content,
  timestamp = new Date(),
  durationMs = null,
  messageMeta = null
) {
  return createMessageCard(role, content, rawForCopy, '', timestamp, durationMs, messageMeta);
}

function setActivity(message) {
  if (!message) {
    activityEl.textContent = '';
    activityEl.classList.add('hidden');
    return;
  }
  activityEl.textContent = message;
  activityEl.classList.remove('hidden');
}

async function animateAssistantText(messageView, finalText, rawForCopy) {
  const chunks = String(finalText ?? '').match(/.{1,28}|\n+/gs) || [''];
  let built = '';
  for (let i = 0; i < chunks.length; i++) {
    built += chunks[i];
    messageView.update(built, rawForCopy);
    if (i < chunks.length - 1) {
      await new Promise((resolve) => setTimeout(resolve, built.length < 500 ? 14 : 7));
    }
  }
}

function summarizeToolUse(block) {
  const pretty = JSON.stringify(block.input ?? {}, null, 2);
  return `Used tool: ${block.name}\n\n\`\`\`json\n${pretty}\n\`\`\``;
}

function extractReviewedFiles(text) {
  const matches = [...String(text ?? '').matchAll(/FILE:\s+([^\n]+)/g)];
  return matches.map((m) => m[1].trim());
}

function detectRepoPathFromPrompt(text) {
  const match = String(text ?? '').match(/([A-Za-z]:\\[^\n]+|\/[^\n]+)/);
  return match ? match[1].trim() : null;
}

function isFullFileRewritePrompt(text) {
  const lower = String(text ?? '').toLowerCase();
  const hasFilePath = /([a-z]:\\[^\n]+|\/[^\n]+\.[a-z0-9_]+)/i.test(lower);
  const rewriteIntent =
    /full source code fix|full rewrite|complete replacement|return the full file|provide the full file|rewrite this file|provide a version of this file|full file rewrite|replacement file|version of this file|modify this file|update this file|correct this file|repair this file/.test(lower);

  return hasFilePath && rewriteIntent;
}

function responseToDisplay(response) {
  const textParts = [];
  for (const block of response.content || []) {
    if (block.type === 'text' && block.text) {
      textParts.push(block.text);
    } else if (block.type === 'tool_use') {
      textParts.push(summarizeToolUse(block));
    } else if (block.type === 'thinking' && block.thinking) {
      textParts.push(`Thinking:\n\n${block.thinking}`);
    }
  }
  return textParts.join('\n\n').trim();
}

function summarizeOlderMessages(messages) {
  if (!messages.length) return '';

  const recent = messages.slice(-8);
  const lines = recent.map((msg, idx) => {
    const label = msg.role === 'user' ? 'User' : 'Assistant';
    const text = String(msg.text ?? '').replace(/\s+/g, ' ').trim();
    const compact = text.length > 220 ? `${text.slice(0, 220)}…` : text;
    return `${idx + 1}. ${label}: ${compact}`;
  });

  return [
    'Earlier conversation summary:',
    ...lines,
  ].join('\n');
}

function maybeRefreshConversationSummary() {
  if (state.messages.length < SUMMARY_TRIGGER_MESSAGES) {
    return;
  }

  const older = state.messages.slice(0, Math.max(0, state.messages.length - MAX_RECENT_MESSAGES));
  if (!older.length) {
    return;
  }

  const summary = summarizeOlderMessages(older);
  if (summary) {
    state.conversationSummary = summary;
  }
}

function buildRequestPayload(userText) {
  maybeRefreshConversationSummary();

  const recentMessages = state.messages.slice(0, -1).slice(-MAX_RECENT_MESSAGES);
  const transcript = [];

  if (state.conversationSummary) {
    transcript.push({
      role: 'system',
      content: [{
        type: 'text',
        text: state.conversationSummary,
      }],
    });
  }

  for (const item of recentMessages) {
    transcript.push({
      role: item.role,
      content: [{ type: 'text', text: item.text }],
    });
  }

  transcript.push({ role: 'user', content: [{ type: 'text', text: userText }] });

  const maxTokens = isFullFileRewritePrompt(userText) ? 12000 : 2048;

  return {
    model: 'local',
    max_tokens: maxTokens,
    system:
      'You are Claw, an offline coding and visual assistant. Use GenerateImage for generation; use EditImage with exact local reference image IDs for edits; use InspectImage for visual analysis when available. Do not claim an image was produced unless a tool returned a real image ID. Prefer clear, readable markdown with fenced code blocks. Keep code copy-friendly and well explained. When the user asks to analyze a file, directory, crate, workspace, or source tree, analyze the actual provided local source context and filesystem structure if present. When the user requests a full file rewrite or complete replacement, prefer returning the complete replacement file without unnecessary preamble.',
    messages: transcript,
    stream: false,
  };
}

async function refreshHealth() {
  try {
    const response = await fetch('/health');
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    const data = await response.json();
    daemonStatusEl.textContent = 'OK';
    runnerStatusEl.textContent = data.runner_messages_url || 'Configured';
    const firstEnable = !imageFeaturesEnabled && data.image_generation_enabled;
    imageFeaturesEnabled = Boolean(data.image_generation_enabled);
    visionEnabled = Boolean(data.vision_enabled);
    imageControls.hidden = !imageFeaturesEnabled;
    document.getElementById('image-library-panel').hidden = !imageFeaturesEnabled;
    imageMode.querySelector('option[value="inspect"]').disabled = !visionEnabled;
    imageMode.querySelector('option[value="chat"]').disabled = Boolean(data.images_only);
    if (data.images_only && ['chat','inspect'].includes(imageMode.value)) imageMode.value = 'generate';
    if (firstEnable) { updateImageMode(); await loadImageLibrary(); }
  } catch (error) {
    daemonStatusEl.textContent = 'Down';
    runnerStatusEl.textContent = error.message;
  }
}

async function submitPrompt(event) {
  event.preventDefault();
  if (sendButton.disabled || imageUploading) return;
  const text = promptEl.value.trim();
  if (!text) return;
  const mode = imageFeaturesEnabled ? imageMode.value : 'chat';
  const references = [...selectedReferences];
  if (['edit','inspect'].includes(mode) && !references.length) {
    imageStatus.textContent = 'Attach an image or select one from the library.';
    return;
  }
  let directPayload = {prompt:text};
  if (mode === 'edit' || mode === 'inspect') directPayload.reference_ids = references;
  if (mode === 'generate' || mode === 'edit') {
    const width = Number(document.getElementById('image-width').value);
    const height = Number(document.getElementById('image-height').value);
    const steps = Number(document.getElementById('image-steps').value);
    const seed = document.getElementById('image-seed').value;
    if (![width,height].every(n => Number.isInteger(n) && n >= 256 && n <= 1536 && n % 32 === 0)
        || width*height > 1572864 || !Number.isInteger(steps) || steps < 1 || steps > 60
        || (seed !== '' && (!Number.isInteger(Number(seed)) || Number(seed) < 0 || Number(seed) > 4294967295))) {
      imageStatus.textContent = 'Use valid multiples of 32, at most 1,572,864 pixels, 1–60 steps and a valid seed.';
      return;
    }
    Object.assign(directPayload,{width,height,steps});
    if (seed !== '') directPayload.seed = Number(seed);
  }
  const contextText = references.length && mode !== 'generate'
    ? text + '\n\nLocal reference image IDs: ' + references.join(', ') : text;

  const userTimestamp = new Date();
  const userMessage = {
    role: 'user',
    text:contextText,
    timestamp: userTimestamp.toISOString(),
    durationMs: null,
  };

  appendMessage('user', contextText, contextText, userTimestamp, null, userMessage);
  state.messages.push(userMessage);

  promptEl.value = '';
  sendButton.disabled = true;
  sendButton.textContent = 'Working…';
  imageUpload.disabled = true;
  imageMode.disabled = true;

  const assistantStartedAt = new Date();
  const assistantMessage = {
    role: 'assistant',
    text: 'Thinking…',
    timestamp: assistantStartedAt.toISOString(),
    durationMs: null,
    promptText: text,
    repoPath: detectRepoPathFromPrompt(text),
    filesReviewed: [],
    feedbackSubmitted: false,
    responseComplete: false,
    isError: false,
  };

  const pendingAssistant = createMessageCard(
    'assistant',
    'Thinking…',
    'Thinking…',
    'pending',
    assistantStartedAt,
    null,
    assistantMessage
  );

  let phaseTimer = null;

  try {
    setActivity('Thinking…');
    phaseTimer = setTimeout(() => setActivity('Generating response…'), 900);

    const endpoint = mode === 'chat' ? '/v1/messages' : '/image-actions/' + mode;
    const response = await fetch(endpoint, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(mode === 'chat' ? buildRequestPayload(contextText) : directPayload),
    });

    const body = await response.json();
    if (!response.ok) {
      throw new Error(body.error || `HTTP ${response.status}`);
    }

    if (phaseTimer) clearTimeout(phaseTimer);

    let assistantText;
    if (mode === 'generate' || mode === 'edit') {
      if (!imageIdPattern.test(body.image_id)) throw new Error('Invalid generated image ID.');
      assistantText = `${mode === 'edit' ? 'Edited' : 'Generated'} image · ${body.width} × ${body.height} · seed ${body.seed}\n\n![Generated image](/images/${body.image_id})`;
      await loadImageLibrary();
    } else if (mode === 'inspect') {
      assistantText = body.text || 'No inspection returned.';
    } else {
      assistantText = responseToDisplay(body) || 'No response text returned.';
      if (assistantText.includes('![Generated image](/images/')) await loadImageLibrary();
    }
    const assistantCompletedAt = new Date();
    const durationMs = assistantCompletedAt.getTime() - assistantStartedAt.getTime();

    assistantMessage.text = assistantText;
    assistantMessage.timestamp = assistantCompletedAt.toISOString();
    assistantMessage.durationMs = durationMs;
    assistantMessage.filesReviewed = extractReviewedFiles(assistantText);
    assistantMessage.responseComplete = true;
    assistantMessage.isError = false;

    setActivity('Generating response…');
    pendingAssistant.card.classList.remove('pending');
    pendingAssistant.setTimestamp(assistantCompletedAt, durationMs);
    if (assistantText.includes('![Generated image](/images/')) {
      pendingAssistant.update(assistantText, assistantText);
    } else {
      await animateAssistantText(pendingAssistant, assistantText, assistantText);
    }

    state.messages.push(assistantMessage);
    setActivity('');
  } catch (error) {
    if (phaseTimer) clearTimeout(phaseTimer);

    const assistantCompletedAt = new Date();
    const durationMs = assistantCompletedAt.getTime() - assistantStartedAt.getTime();
    const failureText = `Request failed:\n\n${error.message}`;

    assistantMessage.text = failureText;
    assistantMessage.timestamp = assistantCompletedAt.toISOString();
    assistantMessage.durationMs = durationMs;
    assistantMessage.responseComplete = false;
    assistantMessage.isError = true;

    pendingAssistant.card.classList.remove('pending');
    pendingAssistant.setTimestamp(assistantCompletedAt, durationMs);
    pendingAssistant.update(failureText, failureText);

    state.messages.push(assistantMessage);
    setActivity('');
  } finally {
    sendButton.disabled = false;
    sendButton.textContent = 'Send';
    imageMode.disabled = false;
    imageUpload.disabled = false;
    promptEl.focus();
  }
}

composer.addEventListener('submit', submitPrompt);

promptEl.addEventListener('keydown', (event) => {
  if (event.key === 'Enter' && event.ctrlKey) {
    composer.requestSubmit();
    event.preventDefault();
  }
});

clearChatButton.addEventListener('click', () => {
  if (sendButton.disabled) return;
  selectedReferences.length = 0;
  renderReferences();
  state.messages.length = 0;
  state.conversationSummary = '';
  messagesEl.innerHTML = '';
  setActivity('');
  promptEl.focus();
});

insertTemplateButton.addEventListener('click', () => {
  const template = [
    'Please help me with this Rust code:',
    '```rust',
    'fn main() {',
    '    println!("hello");',
    '}',
    '```',
  ].join('\n');

  promptEl.value = template;
  promptEl.focus();
});

wrapCodeCheckbox.addEventListener('change', () => {
  state.wrapCode = wrapCodeCheckbox.checked;

  const saved = [...state.messages];
  messagesEl.innerHTML = '';

  for (const item of saved) {
    appendMessage(
      item.role,
      item.text,
      item.text,
      item.timestamp ? new Date(item.timestamp) : new Date(),
      item.durationMs ?? null,
      item
    );
  }
});

refreshHealth();
setInterval(refreshHealth, 10000);
promptEl.focus();
