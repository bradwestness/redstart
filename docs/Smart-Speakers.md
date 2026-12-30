# Smart Speakers & Local Voice Assistants

Redstart supports zero-cloud LAN smart speaker announcements and hands-free two-way voice control without routing your code or agent state through third-party cloud relays.

## 1. Google Home / Nest / Chromecast Spoken Announcements (Zero-Cloud LAN)

`redstart-server` speaks directly to Google Home, Nest Mini, Nest Audio, Nest Hub, and Chromecast devices on your local network using the Google Cast v2 protocol over LAN TLS (`port 8009`) plus an ephemeral, target-IP-locked LAN audio clip server.

### Setup

1. Open **Preferences → Alerts** in the Redstart Web UI, Android app, or iOS app (**Wake-Up Push & Smart Speakers**).
2. Click **Scan LAN Speakers** (or **Scan LAN** on Android) to discover `_googlecast._tcp.local.` speakers on your network.
3. Click **Add** next to any speaker (or manually add a target with transport **Google Home / Cast** and URL `cast://<lan-ip>:8009`).
4. Click **Test** to play a spoken test announcement on the speaker.

Once saved, a Cast speaker automatically receives spoken announcements for every subscribed alert event (`permission`, `elicitation`, `turn_completed`, `schedule`, `notify`, `watch`), and agents can also call the `speak_on_speaker` MCP tool directly:

```json
{
  "name": "speak_on_speaker",
  "arguments": {
    "text": "Tests passed on main. Ready for your review.",
    "speaker": "Office"
  }
}
```

### Local Text-to-Speech (Neural + OS Fallback)

Redstart synthesizes speech locally with zero cloud dependencies:

- **Optional Neural TTS (Recommended):** Point `REDSTART_TTS_URL` at any local OpenAI-compatible `/v1/audio/speech` server (such as Kokoro-FastAPI, Speaches, or a local Voice Lab server):
  ```bash
  REDSTART_TTS_URL=http://127.0.0.1:8880/v1/audio/speech
  REDSTART_TTS_VOICE=af_heart
  REDSTART_TTS_MODEL=kokoro
  # Optional if your self-hosted TTS requires a bearer key:
  # REDSTART_TTS_API_KEY=...
  ```
- **Automatic OS Fallback:** If `REDSTART_TTS_URL` is unset or unreachable, Redstart automatically falls back to built-in OS speech synthesis:
  - **Linux:** `espeak-ng` (or `espeak`)
  - **macOS:** built-in `say`
  - **Windows:** built-in PowerShell `System.Speech` SAPI

> **Security note:** Cast endpoints strictly allow RFC1918 private LAN IPv4 addresses (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`) and serve each synthesized audio clip from an ephemeral random-port listener bound to the LAN interface that rejects every peer IP except the target speaker and requires a single-use 128-bit random URL token.

---

## 2. Two-Way Voice Control (`POST /api/voice/command`)

Redstart exposes an authenticated voice-optimized endpoint for hands-free control from Home Assistant Assist, Apple Siri Shortcuts, Android Tasker, or Google Routines:

```bash
curl -X POST https://<your-host>.ts.net/acp/api/voice/command \
  -H "Authorization: Bearer $REDSTART_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"utterance": "What is running?"}'
```

Supported natural-language intents:

- **Status:** `"status"`, `"what's running"`, `"any updates"` → concise spoken summary of active turns, pending permissions/elicitations, and completed results.
- **Approve / Deny:** `"approve"`, `"allow it"`, `"deny"` → resolves a single unambiguous pending permission request (if multiple are pending or follow-up questions are required, asks you to review in Redstart).
- **Cancel:** `"stop"`, `"cancel"`, `"abort"` → sends `session/cancel` to active turns.
- **Dispatch a task:** `"Ask Claude to run cargo test"` or any free-form prompt → starts a durable background run on the addressed (or default) agent and speaks an immediate confirmation.

Pass `"announce": true` (and optional `"speaker": "Office"`) to also broadcast the spoken reply to your configured LAN Cast speakers.

---

## 3. Home Assistant Assist (Fully Local Two-Way Voice Satellite)

Because `redstart-server` already exposes Streamable HTTP MCP at `https://<your-host>.ts.net/acp/mcp`, Home Assistant Assist works out of the box in two ways:

### Option A: Home Assistant MCP Client Integration (Recommended)

1. In Home Assistant, go to **Settings → Devices & Services → Add Integration → Model Context Protocol**.
2. Enter your Redstart MCP URL (`https://<your-host>.ts.net/acp/mcp`) and Bearer token.
3. Attach the integration to your Assist Conversation Agent. Home Assistant automatically discovers `voice_status`, `delegate_prompt`, `list_agents`, `speak_on_speaker`, and `host_stats`.
4. Talk to any Home Assistant Voice Preview Edition or Wyoming ESP32 satellite:
   - *"Hey Jarvis, ask Redstart what's running."*
   - *"Hey Jarvis, tell Redstart to run the test suite."*

### Option B: Home Assistant `rest_command`

```yaml
rest_command:
  redstart_voice:
    url: "https://<your-host>.ts.net/acp/api/voice/command"
    method: POST
    headers:
      Authorization: "Bearer !secret redstart_token"
      Content-Type: "application/json"
    payload: '{"utterance": "{{ utterance }}", "announce": {{ announce | default(false) | lower }}}'
```

---

## 4. Apple Siri Shortcuts / HomePod

1. Open the **Shortcuts** app on iPhone, iPad, or Mac and create a shortcut named **"Ask Redstart"**.
2. Add **Ask for Input** (Text, prompt *"What should Redstart do?"*).
3. Add **Get Contents of URL**:
   - URL: `https://<your-host>.ts.net/acp/api/voice/command`
   - Method: `POST`
   - Header: `Authorization: Bearer <REDSTART_TOKEN>`
   - Body (JSON): `utterance` = *Provided Input*
4. Add **Get Dictionary Value** for key `spoken_response`, then **Speak Text**.
5. Say *"Hey Siri, Ask Redstart"* from your iPhone, Apple Watch, or HomePod.

---

## 5. Optional Amazon Alexa Custom Skill (`POST /api/voice/alexa`)

Because Amazon Echo devices require Alexa Skills Kit cloud webhooks, this endpoint is **disabled by default** (`404 Not Found`) unless you explicitly opt in by setting `REDSTART_ALEXA_SKILL_ID` (`--alexa-skill-id`) in `server.env` or CLI flags:

```bash
REDSTART_ALEXA_SKILL_ID=amzn1.ask.skill.<your-skill-uuid>
```

1. Create a private (development-stage, never published) Custom Skill in the Alexa Developer Console with invocation name `redstart`.
2. Add custom intents (`StatusIntent`, `ApproveIntent`, `DenyIntent`, `CancelTurnIntent`, and `PromptIntent` with a `prompt` slot of type `AMAZON.SearchQuery` plus optional `agent` slot).
3. Point the skill's HTTPS endpoint (for example through an authenticated reverse proxy or Tailscale Funnel path that injects your `Authorization: Bearer <REDSTART_TOKEN>` header) at `/acp/api/voice/alexa`.
4. `redstart-server` enforces both standard Redstart authentication and constant-time verification of `applicationId == REDSTART_ALEXA_SKILL_ID`.
