/** LAN Google Home / Nest Cast speaker discovery and 1-click registration UI. */
import { apiGet, apiPost } from '@rs/api';
import { $ } from '@rs/dom';

export interface DiscoveredCastSpeaker {
  id: string;
  name: string;
  model: string;
  host: string;
  port: number;
  url: string;
}

interface SpeakerDiscoverResponse {
  speakers?: DiscoveredCastSpeaker[];
  tts?: {
    neural_configured?: boolean;
    neural_host?: string | null;
    os_fallback?: string | null;
    ready?: boolean;
  };
}

export interface SpeakerScanCallbacks {
  defaultEvents: string[];
  existingUrls: () => Set<string>;
  setStatus: (msg: string, isError?: boolean) => void;
  onAdded: () => Promise<void>;
}

async function addDiscoveredSpeaker(
  speaker: DiscoveredCastSpeaker,
  btn: HTMLButtonElement,
  cb: SpeakerScanCallbacks,
): Promise<void> {
  btn.disabled = true;
  try {
    await apiPost('/api/push/endpoints', {
      label: speaker.name,
      kind: 'cast',
      url: speaker.url,
      events: cb.defaultEvents,
      enabled: true,
    });
    cb.setStatus(`Added speaker "${speaker.name}".`);
    await cb.onAdded();
    btn.textContent = 'Added';
  } catch (err) {
    btn.disabled = false;
    cb.setStatus(
      err instanceof Error ? err.message : 'Failed adding Cast speaker.',
      true,
    );
  }
}

export async function runSpeakerScan(
  btn: HTMLButtonElement,
  cb: SpeakerScanCallbacks,
): Promise<void> {
  const resultsEl = $('rs-speaker-scan-results');
  btn.disabled = true;
  cb.setStatus('Scanning local LAN for Google Home / Nest Cast speakers…');
  try {
    const data = await apiGet<SpeakerDiscoverResponse>('/api/speakers/discover');
    const speakers = Array.isArray(data?.speakers) ? data.speakers : [];
    const tts = data?.tts;
    const ttsNote = tts?.neural_configured
      ? `TTS: neural (${tts.neural_host ?? 'configured'})`
      : tts?.os_fallback
      ? `TTS: ${tts.os_fallback}`
      : 'TTS unavailable (install espeak-ng or set REDSTART_TTS_URL)';
    const saved = cb.existingUrls();
    if (resultsEl) {
      resultsEl.innerHTML = '';
      for (const sp of speakers) {
        const row = document.createElement('div');
        row.className = 'rs-push-row';
        const info = document.createElement('div');
        info.className = 'rs-push-info';
        const title = document.createElement('strong');
        title.textContent = sp.name;
        const sub = document.createElement('div');
        sub.className = 'rs-muted rs-mono';
        sub.textContent = `${sp.model} · ${sp.url}`;
        info.appendChild(title);
        info.appendChild(sub);

        const addBtn = document.createElement('button');
        addBtn.type = 'button';
        addBtn.className = 'rs-sm-btn rs-btn-accent';
        addBtn.dataset.speakerAdd = sp.url;
        const alreadySaved = saved.has(sp.url);
        addBtn.textContent = alreadySaved ? 'Added' : 'Add';
        addBtn.disabled = alreadySaved;
        addBtn.addEventListener('click', () => {
          void addDiscoveredSpeaker(sp, addBtn, cb);
        });
        row.appendChild(info);
        row.appendChild(addBtn);
        resultsEl.appendChild(row);
      }
      resultsEl.hidden = speakers.length === 0;
    }
    cb.setStatus(
      speakers.length === 0
        ? `No LAN Cast speakers found. ${ttsNote}.`
        : `Found ${speakers.length} LAN speaker(s). ${ttsNote}.`,
      !tts?.ready,
    );
  } catch (err) {
    cb.setStatus(
      err instanceof Error ? err.message : 'Speaker discovery failed.',
      true,
    );
  } finally {
    btn.disabled = false;
  }
}
