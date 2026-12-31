/** Composer submission, prompt RPC dispatch, optimistic rollback, and keyboard/stop controls. */
import { rpcCall } from '@rs/api';
import { renderPendingAttachments, restoreFailedComposerDraft } from '@rs/attachments';
import { executeLocalSlashCommand, parseLocalSlashCommand } from '@rs/commands';
import {
  bindComposerMarkdown,
  handleComposerMarkdownKeydown,
  syncComposerMarkdownOverlay,
} from '@rs/composer_markdown';
import { handleComposerArrowKey, resetComposerHistoryNav } from '@rs/composer_wrap';
import { $, getErrorMessage, isRecord } from '@rs/dom';
import { syncExternalCliBanner } from '@rs/external_cli_banner';
import { cancelPendingInteractiveForSession } from '@rs/interactive_state';
import * as mentions from '@rs/mentions';
import { trySubmitPendingElicitationFromComposer } from '@rs/phase3_composer';
import { dispatchPanelAction } from '@rs/panel_store';
import * as plan from '@rs/plan';
import { applyPrefsUI, syncComposerActionButton } from '@rs/prefs';
import { drainPromptQueue, enqueuePrompt } from '@rs/queue';
import { dispatchSessionAction } from '@rs/session_store';
import { refreshSessions, upsertLocalSession } from '@rs/sessions';
import { appHooks, showTransientNotice, state } from '@rs/state';
import { markSessionActiveStart, notifyTurnReady } from '@rs/tab_status';
import { renderTimeline, setLiveActivity } from '@rs/timeline';
import { prefs, ttsFlush, ttsStop } from '@rs/tts';
import type {
  PendingFile,
  PendingImage,
  TimelineItem,
  UserAttachment,
  UserTimelineItem,
} from '@rs/types';
import { extractComposerAttachments } from '@rs/user_attachments';
import { pttState, stopPtt } from '@rs/voice';

export const TRANSIENT_BUSY_RE =
  /^\s*busy\s*$|being cancell?ed|during cancel|wait for it to finish|already running|(?:prompt|turn|request) in progress|session(?: is)? busy|session_busy|agent is busy|currently busy|active turn|turn is running|concurrent (?:prompt|turn|session)/i;

export interface DispatchPromptOptions {
  text: string;
  images?: PendingImage[];
  files?: PendingFile[];
  interrupt?: boolean;
}

type PromptBlock =
  | { type: 'image'; mimeType: string; data: string }
  | { type: 'audio'; mimeType?: string; data?: string }
  | { type: 'resource'; resource: { uri: string; mimeType: string; text: string } }
  | { type: 'text'; text: string };

let composerEventsBound = false;

function clearComposerInput(input: HTMLTextAreaElement, clearAttachments: boolean): void {
  input.value = '';
  syncComposerMarkdownOverlay(input);
  if (globalThis.matchMedia?.('(max-width: 768px)').matches) input.blur();
  if (clearAttachments) {
    state.pendingImages = [];
    state.pendingFiles = [];
    renderPendingAttachments();
  }
  if (state.sessionId) state.drafts.delete(state.sessionId);
}

export { restoreFailedComposerDraft };

export function removeOptimisticPromptItem(
  sid: string | null,
  item: UserTimelineItem | null,
  token: number | null = null,
): void {
  const drop = (list: TimelineItem[] | null | undefined): boolean => {
    const idx = Array.isArray(list)
      ? list.findLastIndex(
        (e) => e === item || (token != null && e.type === 'user' && e._dispatchToken === token),
      )
      : -1;
    if (idx < 0 || !list) return false;
    list.splice(idx, 1);
    return true;
  };
  let removedCur = false;
  if (state.sessionId === sid) {
    removedCur = drop(state.items);
    if (state.isReplaying) drop(state.replayBuffer);
  }
  if (sid) drop(state.sessionCache.get(sid)?.items);
  if (removedCur) renderTimeline();
}

function clearOptimisticSteeredFlag(
  sid: string | null,
  item: UserTimelineItem | null,
  token: number | null = null,
): void {
  if (item) item._steered = false;
  const clearIn = (list: TimelineItem[] | null | undefined): void => {
    if (!Array.isArray(list)) return;
    for (const e of list) {
      if (e.type === 'user' && (e === item || (token != null && e._dispatchToken === token))) {
        e._steered = false;
      }
    }
  };
  if (state.sessionId === sid) {
    clearIn(state.items);
    if (state.isReplaying) clearIn(state.replayBuffer);
  }
  if (sid) clearIn(state.sessionCache.get(sid)?.items);
}

function buildPromptPayload(
  text: string,
  images: readonly PendingImage[],
  files: readonly PendingFile[],
): { blocks: PromptBlock[]; displayText: string; attachments: UserAttachment[] } {
  const blocks: PromptBlock[] = [];
  for (const i of images) blocks.push({ type: 'image', mimeType: i.mimeType, data: i.data });
  const labels: string[] = [];
  const notes: string[] = [];
  for (const f of files) {
    if (f.uploading || f.error) continue;
    labels.push(f.name);
    if (f.kind === 'audio') blocks.push({ type: 'audio', mimeType: f.mimeType, data: f.data });
    else if (f.kind === 'uploaded' && f.serverPath) {
      notes.push(`[Attached file: ${f.serverPath} (${f.mimeType || 'application/octet-stream'})]`);
    } else {
      const resource = {
        uri: `attachment://${encodeURIComponent(f.name)}`,
        mimeType: f.mimeType || 'text/plain',
        text: f.text || '',
      };
      blocks.push({ type: 'resource', resource });
    }
  }
  const combined = [text, ...notes].filter(Boolean).join('\n');
  if (combined) blocks.push({ type: 'text', text: combined });
  const attachments = extractComposerAttachments(images, files);
  const fallback = labels.length
    ? `[Attached ${labels.join(', ')}]`
    : (images.length === 1 ? '[Image attached]' : `[${images.length} images attached]`);
  const displayText = text || fallback;
  return { blocks, displayText, attachments };
}

export async function dispatchPrompt(opts: DispatchPromptOptions): Promise<void> {
  const { text, images = [], files = [], interrupt = false } = opts;
  const originSid = state.sessionId;
  const originAgentId = state.activeAgentId;
  if (appHooks.isHardIncompatibleServer()) {
    return restoreFailedComposerDraft(text, images, files, originSid, originAgentId);
  }
  const ready = await appHooks.ensureSessionConnectedForSend();
  if (
    !ready || !state.sessionId ||
    (originSid && state.sessionId !== originSid) ||
    (originAgentId && state.activeAgentId && state.activeAgentId !== originAgentId)
  ) {
    return restoreFailedComposerDraft(text, images, files, originSid, originAgentId);
  }
  const isBusyNow = state.isGenerating || state.activeTurns.has(state.sessionId);
  if (isBusyNow && !interrupt && prefs.busySendMode !== 'interrupt') {
    return void enqueuePrompt(state.sessionId, { text, images, files });
  }
  const useSteerExt = Boolean(isBusyNow && (interrupt || prefs.busySendMode === 'interrupt'));
  const { blocks, displayText, attachments } = buildPromptPayload(text, images, files);
  if (!blocks.length) {
    return restoreFailedComposerDraft(text, images, files, state.sessionId, state.activeAgentId);
  }
  const [token, sid, promptCwd] = [++state.promptDispatchSeq, state.sessionId, state.cwd];
  const sendAgentId = state.activeAgentId;
  const [savedImages, savedFiles] = [images.slice(), files.slice()];
  const optimisticItem: UserTimelineItem = {
    type: 'user',
    body: displayText,
    ...(attachments.length ? { attachments } : {}),
    _steered: useSteerExt,
    _dispatchToken: token,
  };
  const setActive = (label: string): void => {
    plan.setSessionActiveTurn(sid, label, sendAgentId);
    setLiveActivity(label);
  };
  Object.assign(state, {
    planSteps: [],
    planVisibleOverride: null,
    isPinnedToBottom: true,
    autoScrollingUntil: Date.now() + 250,
    unseenUpdates: 0,
  });
  dispatchPanelAction({ type: 'timeline_user_wheel_down' });
  plan.renderPlanBar();
  (state.isReplaying && Array.isArray(state.replayBuffer) ? state.replayBuffer : state.items)
    .push(optimisticItem);
  dispatchSessionAction({ type: 'ws_live_event' });
  plan.updateJumpLatestBtn();
  upsertLocalSession(sid, { cwd: promptCwd }, true);
  state.localPromptSessions.set(sid, token);
  syncExternalCliBanner();
  markSessionActiveStart(sid);
  setActive('Thinking…');
  renderTimeline();
  plan.saveSessionCache();
  let switchedAway = false;
  let transientBusy = false;
  const isLatest = (): boolean => state.localPromptSessions.get(sid) === token;
  try {
    const meta = useSteerExt ? { _meta: { redstart: { queueMode: 'steer', cwd: promptCwd } } } : {};
    const promptRes = await rpcCall<unknown>('session/prompt', {
      sessionId: sid,
      prompt: blocks,
      ...meta,
    });
    const stopReason = isRecord(promptRes) && typeof promptRes.stopReason === 'string'
      ? promptRes.stopReason
      : undefined;
    if (stopReason === 'queued' || stopReason === 'steered') {
      switchedAway = true;
      if (stopReason === 'queued') removeOptimisticPromptItem(sid, optimisticItem, token);
      if (stopReason === 'steered' && state.sessionId === sid && isLatest()) setActive('Steering…');
    } else {
      clearOptimisticSteeredFlag(sid, optimisticItem, token);
      if (isLatest()) {
        if (state.sessionId === sid && state.planSteps.length) {
          state.planSteps = plan.finalizePlanSteps(state.planSteps, stopReason);
        }
        notifyTurnReady(sid, stopReason);
      }
    }
  } catch (err) {
    clearOptimisticSteeredFlag(sid, optimisticItem, token);
    const msg = getErrorMessage(err, '');
    if (msg === 'Connection switched' || msg === 'Disconnected' || msg === 'Reconnecting') {
      switchedAway = true;
    } else if (TRANSIENT_BUSY_RE.test(msg)) {
      transientBusy = true;
      if (isLatest()) {
        removeOptimisticPromptItem(sid, optimisticItem, token);
        restoreFailedComposerDraft(text, savedImages, savedFiles, sid, sendAgentId);
      }
    } else if (state.sessionId === sid && isLatest()) {
      state.items.push({ type: 'agent', thought: '', body: `Error: ${msg}` });
      renderTimeline();
    }
  } finally {
    if (isLatest()) {
      if (!transientBusy && !switchedAway) {
        cancelPendingInteractiveForSession(sid);
        plan.clearSessionActiveTurn(sid, token);
        if (state.sessionId === sid) {
          ttsFlush();
          setLiveActivity(null);
          drainPromptQueue(sid);
        }
      } else {
        state.localPromptSessions.delete(sid);
        if (transientBusy && state.sessionId === sid) {
          setLiveActivity(null);
          showTransientNotice(
            'Previous turn is still wrapping up — try sending again in a moment.',
            4500,
          );
        } else if (state.sessionId === sid) ttsFlush();
        void plan.syncActiveTurns();
      }
    }
    void refreshSessions();
    void appHooks.refreshInspector();
  }
}

export async function handleComposerSubmit(e: Event): Promise<void> {
  e.preventDefault();
  if (appHooks.isHardIncompatibleServer()) return;
  resetComposerHistoryNav();
  const input = $<HTMLTextAreaElement>('rs-prompt-input');
  if (!input) return;
  const text = input.value.trim();
  if (state.pendingFiles.some((f) => f.uploading)) return;
  const readyFiles = state.pendingFiles.filter((f) => !f.error);
  if (!text && !state.pendingImages.length && !readyFiles.length) return;
  const [images, files] = [state.pendingImages.slice(), readyFiles.slice()];
  const finishLocal = (): void => {
    clearComposerInput(input, false);
    mentions.renderSlashPopup();
    syncComposerActionButton();
  };
  if (!images.length && !files.length && parseLocalSlashCommand(text)) {
    finishLocal();
    return void (await executeLocalSlashCommand(text));
  }
  const elicit = trySubmitPendingElicitationFromComposer(text, images, files);
  if (elicit === 'submitted') return finishLocal();
  if (elicit === 'blocked') return;
  const activeTurn = Boolean(
    state.sessionId && (state.isGenerating || state.activeTurns.has(state.sessionId)),
  );
  clearComposerInput(input, true);
  if (
    activeTurn && prefs.busySendMode !== 'interrupt' &&
    state.ws?.readyState === WebSocket.OPEN && !state.isReplaying
  ) {
    void enqueuePrompt(state.sessionId, { text, images, files });
    return mentions.renderSlashPopup();
  }
  await dispatchPrompt({
    text,
    images,
    files,
    interrupt: activeTurn && prefs.busySendMode === 'interrupt',
  });
}

export function bindComposerEvents(): void {
  if (composerEventsBound || typeof document === 'undefined') return;
  composerEventsBound = true;
  applyPrefsUI();
  const formEl = $<HTMLFormElement>('rs-composer-form');
  if (formEl) formEl.onsubmit = (e: SubmitEvent) => void handleComposerSubmit(e);
  const submitForm = (popup: HTMLElement | null): void => {
    if (popup) popup.hidden = true;
    $<HTMLFormElement>('rs-composer-form')?.requestSubmit();
  };
  let shiftHeld = false;
  const inputEl = $<HTMLTextAreaElement>('rs-prompt-input');
  if (inputEl) {
    bindComposerMarkdown(inputEl);
    inputEl.addEventListener('input', () => {
      syncComposerMarkdownOverlay(inputEl);
      if (inputEl.value.trim().length > 0) appHooks.hideActiveNudge();
      plan.saveCurrentDraft();
      resetComposerHistoryNav();
      mentions.renderSlashPopup();
      syncComposerActionButton();
    });
    inputEl.addEventListener('click', mentions.renderSlashPopup);
    inputEl.addEventListener('keydown', (e: KeyboardEvent) => {
      if (e.key === 'Shift') shiftHeld = true;
      const popup = $('rs-slash-popup');
      const ac = mentions.autocompleteState;
      const count = ac.slashMatches.length;
      const isEnter = (e.key === 'Enter' || e.keyCode === 13) && !e.isComposing;
      if (popup && !popup.hidden && count) {
        if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
          e.preventDefault();
          ac.slashSelectedIdx = (ac.slashSelectedIdx + (e.key === 'ArrowDown' ? 1 : -1) + count) %
            count;
          return mentions.renderSlashPopup();
        }
        if (e.key === 'Tab' || (isEnter && !e.shiftKey)) {
          e.preventDefault();
          return void mentions.acceptSlashMatch(ac.slashSelectedIdx);
        }
        if (e.key === 'Escape') {
          e.preventDefault();
          return mentions.hideAutocompletePopup(popup);
        }
      }
      if (handleComposerMarkdownKeydown(e, inputEl)) return;
      if (handleComposerArrowKey(e, inputEl)) return;
      const sendKey = (prefs.enterToSend && !e.shiftKey) ||
        (!prefs.enterToSend && (e.ctrlKey || e.metaKey));
      if (isEnter && sendKey) {
        e.preventDefault();
        submitForm(popup);
      }
    });
    const clearShift = (): void => void (shiftHeld = false);
    inputEl.addEventListener('keyup', (e: KeyboardEvent) => e.key === 'Shift' && clearShift());
    inputEl.addEventListener('blur', clearShift);
    inputEl.addEventListener('beforeinput', (e: InputEvent) => {
      if (!prefs.enterToSend || e.inputType !== 'insertLineBreak' || shiftHeld || e.isComposing) {
        return;
      }
      e.preventDefault();
      const popup = $('rs-slash-popup');
      const ac = mentions.autocompleteState;
      if (popup && !popup.hidden && ac.slashMatches.length) {
        return void mentions.acceptSlashMatch(ac.slashSelectedIdx);
      }
      submitForm(popup);
    });
  }
  const stopBtn = $<HTMLButtonElement>('rs-stop-btn');
  if (stopBtn) {
    stopBtn.onclick = () => {
      ttsStop();
      if (pttState.active) stopPtt(true);
      if (state.ws?.readyState !== WebSocket.OPEN || !state.sessionId) return;
      const sid = state.sessionId;
      const cancel = { jsonrpc: '2.0', method: 'session/cancel', params: { sessionId: sid } };
      state.ws.send(JSON.stringify(cancel));
      cancelPendingInteractiveForSession(sid);
      plan.clearSessionActiveTurn(sid);
      setLiveActivity(null);
    };
  }
}

appHooks.dispatchPrompt = dispatchPrompt;
