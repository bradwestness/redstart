/** Composer-driven answer matching and submission for pending elicitations and permission prompts. */
import { $ } from '@rs/dom';
import { respondElicitation } from '@rs/elicitation';
import { getActivePendingElicitation } from '@rs/phase3';
import { appHooks, showTransientNotice } from '@rs/state';
import type {
  AskQuestionItem,
  ElicitationField,
  ElicitationTimelineItem,
  PendingFile,
  PendingImage,
  PermissionTimelineItem,
} from '@rs/types';

export interface ElicitationOptionCandidate {
  value: string;
  label: string;
  rawValue?: unknown;
}

export interface ElicitationOptionContainer {
  options?: readonly ElicitationOptionCandidate[];
}

const optVal = (o: ElicitationOptionCandidate): unknown =>
  o.rawValue !== undefined ? o.rawValue : o.value;

function parseLineAnswers(
  ans: string,
  expectedCount: number,
): Array<{ targetIdx: number; clean: string }> | null {
  const lines = ans.split(/\r?\n/).map((l) => l.trim()).filter(Boolean);
  const hasNumbered = lines.length >= 2 && lines.every((l) => /^\d+[.):]\s*/.test(l));
  if (!hasNumbered && lines.length !== expectedCount) return null;
  return lines.map((line, idx) => {
    const m = line.match(/^(\d+)[.):]\s*(.*)$/);
    const m1 = m?.[1];
    const m2 = m?.[2];
    return {
      targetIdx: m1 !== undefined ? Number.parseInt(m1, 10) - 1 : idx,
      clean: m2 !== undefined ? m2.trim() : line,
    };
  });
}

export function matchElicitationOptionValue(
  field: ElicitationOptionContainer | null | undefined,
  rawAnswer: unknown,
): unknown {
  const ans = String(rawAnswer || '').trim();
  const opts = field && Array.isArray(field.options) ? field.options : [];
  if (!ans || !opts.length) return null;
  const low = ans.toLowerCase();
  const exactVal = opts.find((o) => String(o.value || '').toLowerCase() === low);
  if (exactVal) return optVal(exactVal);
  if (/^\d+$/.test(ans)) {
    const hit = opts[Number.parseInt(ans, 10) - 1];
    if (hit) return optVal(hit);
  }
  if (low === 'recommended' || low === 'all recommended') {
    const rec = opts.find((o) => String(o.label || '').toLowerCase().includes('(recommended)'));
    if (rec) return optVal(rec);
  }
  const exactLbl = opts.find((o) => String(o.label || '').trim().toLowerCase() === low);
  if (exactLbl) return optVal(exactLbl);
  const prefixMatches = opts.filter((o) =>
    String(o.label || '').trim().toLowerCase().startsWith(low)
  );
  if (prefixMatches.length === 1 && prefixMatches[0]) return optVal(prefixMatches[0]);
  return null;
}

function assignContent(content: Record<string, unknown>, key: string, value: unknown): boolean {
  content[key] = value;
  return true;
}

export function assignComposerFieldAnswer(
  content: Record<string, unknown>,
  field: ElicitationField | null | undefined,
  otherField: ElicitationField | null | undefined,
  rawAnswer: unknown,
): boolean {
  const ans = String(rawAnswer || '').trim();
  if (!ans || !field) return false;
  if (field.fieldType === 'enum') {
    const matched = matchElicitationOptionValue(field, ans);
    if (matched !== null) return assignContent(content, field.name, matched);
    return otherField ? assignContent(content, otherField.name, ans) : false;
  }
  if (field.fieldType === 'multi_enum') {
    const parts = ans.split(/[,;]+/).map((s) => s.trim()).filter(Boolean);
    const matched = parts
      .map((p) => matchElicitationOptionValue(field, p))
      .filter((v) => v !== null);
    if (matched.length && matched.length === parts.length) {
      return assignContent(content, field.name, matched);
    }
    return otherField ? assignContent(content, otherField.name, ans) : false;
  }
  if (field.fieldType === 'boolean') {
    const low = ans.toLowerCase();
    if (['true', 'yes', 'y', '1', 'on'].includes(low)) {
      return assignContent(content, field.name, true);
    }
    if (['false', 'no', 'n', '0', 'off'].includes(low)) {
      return assignContent(content, field.name, false);
    }
    return false;
  }
  if (field.fieldType === 'integer') {
    if (!/^[+-]?\d+$/.test(ans)) return false;
    const n = Number.parseInt(ans, 10);
    return Number.isSafeInteger(n) ? assignContent(content, field.name, n) : false;
  }
  if (field.fieldType === 'number') {
    const n = Number(ans);
    return Number.isFinite(n) ? assignContent(content, field.name, n) : false;
  }
  return assignContent(content, field.name, ans);
}

export function buildComposerElicitationContent(
  item: ElicitationTimelineItem | null | undefined,
  rawText: unknown,
): Record<string, unknown> | null {
  const ans = String(rawText || '').trim();
  if (!item || item.mode !== 'form' || !ans) return null;
  const fields = Array.isArray(item.fields) ? item.fields : [];
  if (!fields.length) return null;
  const byName = new Map(fields.map((f) => [f.name, f]));
  const otherMap = new Map<string, ElicitationField>();
  const companionNames = new Set<string>();
  for (const f of fields) {
    if (f.name.endsWith('_other')) {
      const base = f.name.slice(0, -6);
      if (byName.has(base)) {
        otherMap.set(base, f);
        companionNames.add(f.name);
      }
    }
  }
  const primaryFields = fields.filter((f) => !companionNames.has(f.name));
  const content: Record<string, unknown> = Object.create(null);

  if (primaryFields.length === 1 && primaryFields[0]) {
    assignComposerFieldAnswer(content, primaryFields[0], otherMap.get(primaryFields[0].name), ans);
  } else if (primaryFields.length > 1) {
    const parsedLines = parseLineAnswers(ans, primaryFields.length);
    if (parsedLines) {
      for (const { targetIdx, clean } of parsedLines) {
        const pf = targetIdx >= 0 ? primaryFields[targetIdx] : undefined;
        if (pf) assignComposerFieldAnswer(content, pf, otherMap.get(pf.name), clean);
      }
    } else if (/\b(all\s+)?recommended\b/i.test(ans)) {
      for (const pf of primaryFields) {
        const rec = matchElicitationOptionValue(pf, 'recommended');
        if (rec !== null) content[pf.name] = rec;
      }
    } else {
      const firstOther = primaryFields[0] ? otherMap.get(primaryFields[0].name) : undefined;
      if (primaryFields.every((f) => !f.required) && firstOther) content[firstOther.name] = ans;
    }
  }

  if (!Object.keys(content).length) return null;
  for (const f of fields) {
    if (f.required && !(f.name in content)) return null;
  }
  return content;
}

export function buildComposerPermissionAnswers(
  item: PermissionTimelineItem | null | undefined,
  rawText: unknown,
): Record<string, string> | null {
  const ans = String(rawText || '').trim();
  const qs = item && Array.isArray(item.questions) ? item.questions : [];
  if (!ans || !qs.length) return null;
  const matchQ = (q: AskQuestionItem, text: string): string => {
    const opts = (q.options || []).map((o) => ({ value: o.label, label: o.label }));
    const matched = matchElicitationOptionValue({ options: opts }, text);
    return matched !== null && matched !== '' ? String(matched) : text;
  };
  const answers: Record<string, string> = {};
  if (qs.length === 1 && qs[0]) {
    answers['0'] = matchQ(qs[0], ans);
  } else {
    const parsedLines = parseLineAnswers(ans, qs.length);
    if (parsedLines) {
      for (const { targetIdx, clean } of parsedLines) {
        const q = targetIdx >= 0 ? qs[targetIdx] : undefined;
        if (q && clean) answers[String(targetIdx)] = matchQ(q, clean);
      }
    } else if (/\b(all\s+)?recommended\b/i.test(ans)) {
      qs.forEach((q, qi) => {
        answers[String(qi)] = matchQ(q, 'recommended');
      });
    } else {
      answers['0'] = ans;
    }
  }
  return Object.keys(answers).length ? answers : null;
}

export function trySubmitPendingElicitationFromComposer(
  text: string,
  images: readonly PendingImage[],
  files: readonly PendingFile[],
): 'submitted' | 'blocked' | null {
  const item = getActivePendingElicitation();
  if (!item) return null;
  if (!images.length && !files.length && text) {
    if (item.type === 'permission') {
      const answers = buildComposerPermissionAnswers(item, text);
      if (answers) {
        const opts = item.options || [];
        const submitOpt = opts.find((o) => String(o.kind || '').includes('allow')) ?? opts[0] ??
          null;
        return appHooks.respondPermission(item, submitOpt, answers) ? 'submitted' : 'blocked';
      }
    } else {
      const content = buildComposerElicitationContent(item, text);
      if (content) return respondElicitation(item, 'accept', content) ? 'submitted' : 'blocked';
    }
  }
  const tl = $('rs-timeline');
  if (tl) tl.scrollTop = tl.scrollHeight;
  showTransientNotice('Agent is waiting for the input card above — submit or decline it first.');
  return 'blocked';
}
