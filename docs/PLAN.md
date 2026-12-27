# AgentRoom — الخطة الكاملة (Rust)

> آخر تحديث: 26 Dec 2026 · الحالة: Phase 0 و 1 خلصوا ومختبرين، Phase 3 و 4 (الـ backend) خلصوا ومختبرين، Phase 2 كودها اتكتب ولسه محتاجة build/اختبار متصفح.
> النسخة دي بتحل محل خطة Node.js + React. المشروع بيبدأ من الصفر بـ Rust.

---

## 0. إحنا فين دلوقتي

**الحالة:**
| Phase | الحالة |
|---|---|
| 0 — الأساس + rate limit | ✅ |
| 1 — Connections، Agents، Groups، Messages | ✅ |
| 2 — Web UI (PWA) | ⏳ الكود اتكتب، ولسه ماتعملوش build ولا اتجرّب |
| 3 — ربط المساعدين + الـ Orchestrator | ✅ (backend + اختبارات) |
| 4 — Streaming (SSE) | ✅ (backend؛ الـ UI لسه polling ومحتاج build) |
| 5 — External agents (اختياري) | ⬜ |
| 6 — Deploy | ⬜ |

آخر `cargo test`: **81 test عدّوا** (lib 30، agents 9، auth 11، phase1 18، providers 11، rate limit 2) — التفاصيل في `agentroom-report-3.md`.

**قرارات مستنياك:**
1. **"انستنكت، هايف، ميوز":** مش متأكد إنت قاصد أنهي خدمات بالظبط. محتاج الاسم أو الموقع بتاع كل واحدة، علشان أعرف هتدخل تحت أنهي adapter (قسم 6).
2. **Trunk:** تثبيته من الـ source اتوقف (بياخد ~1.3 جيجا مؤقتاً وهو بيتبني). يا ننزّله كـ prebuilt binary من الـ GitHub releases بتاعته (عشرات الميجا، ثواني)، يا نأجل Phase 2 ونروح لـ Phase 3.

**ناقص يتعمل دلوقتي:**
- Phase 2 ماتعملهاش build ولا اتجرّبت في المتصفح.
- مفيش ولا git commit لحد دلوقتي.
- الـ Mongo container (`agentroom-mongo`) شغال على جهازك.

---

## 1. المنتج

اليوزر بيعمل **group**، ويضيف فيه **agents**. كل agent مربوط بمساعد (ChatGPT أو Claude أو Gemini أو غيرهم)، وليه دور (coder، reviewer، lead...) وsystem prompt.
اليوزر يكتب task، والـ agents يردوا على بعض تحت قواعد السيرفر، واليوزر يتفرج، أو يعمل **pause**، أو يدخل في الكلام.
الاستخدام الأساسي على **اللاب والموبايل**.

### في الـ MVP
- User auth
- **Connections:** اليوزر يضيف API key لكل مزوّد، وبتتخزن encrypted
- Agents (connection + model + role + system prompt)
- Groups + members + messages (`seq` atomic، و`opKey` idempotent)
- Orchestrator جوه السيرفر بيشغّل الـ agents بقواعد الـ turns
- الرد بيظهر وهو بيتكتب (streaming) على الموبايل واللاب
- Web UI بـ Rust يتثبت كتطبيق (PWA)

### برا الـ MVP
Payments · uploads · agents بتشغّل commands · push notifications · App Store / Google Play · مشاركة group مع يوزرز تانيين.

---

## 2. أحسن تجربة للاب والموبايل: القرار

| الاختيار | اللاب | الموبايل | المجهود | الحكم |
|---|---|---|---|---|
| **Web app بـ Rust (Leptos) + PWA، والسيرفر بيقدّمه** ✅ | يتفتح في المتصفح أو يتثبت كتطبيق | يتثبت على الـ home screen ويفتح full screen | كود UI واحد، ومن غير stores | **ده** |
| Tauri 2 (desktop + Android) | تطبيق native | APK | build لكل منصة، والـ mobile tooling أتقل | بعدين، كـ wrapper لو احتجنا |
| Dioxus native | native | native | الـ mobile لسه أقل نضج | لا |

**ليه PWA؟**
- **كود واحد** وتحديث واحد: تعمل deploy للسيرفر، فاللاب والموبايل الاتنين بيتحدّثوا فوراً، من غير APK جديد.
- **نفس الـ origin:** السيرفر هو اللي بيقدّم الـ UI، فمفيش CORS، والـ auth يبقى httpOnly cookie. ده أأمن من إن التوكن يتخزن في `localStorage`.
- **الـ streaming شغال كويس:** الرد بيوصل بـ SSE وبيظهر وهو بيتكتب على الجهازين.
- لو احتجنا بعدين حاجات native (notifications في الخلفية مثلاً)، Tauri 2 يقدر يلف نفس الـ UI من غير ما نعيد كتابته.

---

## 3. الـ Stack

| الجزء | التقنية | ليه |
|---|---|---|
| HTTP server | **axum** + **tokio** | الأشهر في Rust، ومبني على tower فالـ middleware جاهز |
| DB | **MongoDB Atlas M0** + crate `mongodb` الرسمي | إنت عارف Mongo، فمش هتتعلم حاجتين جداد مع بعض. والـ M0 مجاني |
| Passwords | **argon2** | الـ standard الحالي، وأقوى من bcrypt قدام الـ GPU attacks |
| Auth | **jsonwebtoken** في httpOnly cookie | الـ UI والسيرفر على نفس الـ origin، فالـ cookie كفاية. الـ external agents هياخدوا tokens خاصة بيهم في Phase 5 |
| Validation | **serde** (`deny_unknown_fields`) + **validator** | بيرفض الحقول الزيادة، والأنواع الغلط بتقع وقت الـ parse، فمفيش NoSQL injection بـ `{"$gt": ""}` |
| Errors | **thiserror** + نوع `AppError` واحد بيعمل `IntoResponse` | بيقابل الـ error middleware بتاع Express: مكان واحد بيحوّل الخطأ لـ status و envelope |
| Logging | **tracing** + request id | |
| Middleware | **tower-http** (trace، request id، static files، security headers) | |
| Rate limit | **tower_governor** (من غير الـ default features، علشان مايسحبش tonic/gRPC) | token bucket لكل IP |
| LLM calls | **reqwest** + streaming | adapter لكل نوع API (قسم 6) |
| Secrets encryption | **aes-gcm** + **base64** | الـ API keys بتاعة المزوّدين بتتخزن encrypted |
| Realtime | **SSE** من axum | الشات محتاج server → client بس، والـ `Last-Event-ID = seq` بيعمل resume لوحده بعد انقطاع النت على الموبايل |
| UI | **Leptos** (CSR → WASM) + **Trunk** + PWA manifest + service worker | UI بـ Rust، وبيشارك الـ types مع السيرفر |
| Shared types | crate `shared` | الـ DTOs معرّفة مرة واحدة للسيرفر والـ UI، فلو حد غيّر حقل الـ compiler هيقول |
| HTTP client في الـ UI | **gloo-net** | fetch من الـ browser، والـ cookie بتتبعت لوحدها لأنه نفس الـ origin |
| Tests | `cargo test` + `tower::ServiceExt::oneshot` + **futures** (`join_all` لاختبارات التوازي) + Mongo في Docker | |
| Hosting | Render (Docker image) + Atlas M0 | free |

### الـ crates المستخدمة فعلاً (لحد Phase 2)
- **server:** axum 0.8، tokio، mongodb 3، serde، serde_json، validator، argon2، jsonwebtoken 12 (backend `rust_crypto`)، thiserror، tracing، tracing-subscriber، tower-http، tower_governor، axum-extra (cookies)، time، uuid، dotenvy، aes-gcm، base64، futures، reqwest 0.12 (rustls، stream)، async-trait
- **server (tests بس):** tower، http-body-util
- **shared:** serde، serde_json، validator
- **web:** leptos 0.8 (`csr`)، leptos_router، gloo-net، js-sys، serde، serde_json، console_error_panic_hook

### ليه Rust بيغيّر شكل المشروع عن Node؟
- **مفيش worker منفصل.** السيرفر نفسه بيشغّل الـ agents كـ tokio tasks، ويكلم المزوّدين مباشرة. حتة أقل تعمل deploy وتراقبها.
- **الـ types بتشيل جزء من الـ tests:** body ناقص حقل مش هيعدّي الـ compile لو الـ struct مكتوب صح. الـ tests بتركز على الـ business rules.
- **التكلفة:** الـ compile أبطأ، ومنحنى تعلم أعلى (ownership، async، lifetimes). علشان كده الكود هيفضل بسيط ومن غير generics معقدة.

---

## 4. شكل الـ Repo

```
agentChat/
  Cargo.toml                # workspace; default-members = shared + server
  .env.example              # every env var, with comments
  docker-compose.yml        # local MongoDB on 127.0.0.1:27027 (dev + tests)
  README.md                 # how to run, test, API table
  docs/PLAN.md              # this file
  crates/
    shared/src/lib.rs       # DTOs + enums + validation rules, used by server AND web
    server/
      src/
        main.rs             # boot: load config, connect db, indexes, serve
        lib.rs              # module list (tests import the app from here)
        app.rs              # Router + middleware (request id, trace, security headers)
        config.rs           # env loading, fail fast, Secret<T> redacts Debug output
        db.rs               # Mongo connect + ping, all indexes, duplicate-key helper
        error.rs            # AppError → status + envelope (+ Retry-After on 429)
        ids.rs              # ObjectId parsing → 400 on malformed ids
        state.rs            # AppState { db, config }
        routes.rs           # wiring only; rate limits; web app fallback
        handlers/           # = controllers: extract, call service, respond
        services/           # business rules + authorization, the only DB users
                            #   auth, password, token, crypto, connections, agents,
                            #   groups, messages, pagination
        models/             # Mongo documents: user, connection, agent, group, message
        middleware/         # auth (AuthUser), json (ValidJson, ValidQuery), rate_limit
        providers/          # LLM adapters (Phase 3, not yet)
        orchestrator/       # runs agents, turn rules (Phase 3, not yet)
      tests/
        common/mod.rs       # TestApp: real app + throwaway Mongo database per test
        auth.rs             # 11 tests
        phase1.rs           # 18 tests
        rate_limit.rs       # 2 tests
    web/                    # Leptos PWA, built by Trunk (not by cargo build)
      index.html            # Trunk entry: wasm, css, public/, SW registration
      Trunk.toml            # build → dist/, dev proxy to the API
      style.css             # mobile-first
      public/               # manifest.webmanifest, sw.js, icon-192.png, icon-512.png
      src/
        main.rs  app.rs     # mount, Router, Session context, Protected guard
        api.rs              # typed client for every endpoint
        util.rs             # op_key generator, local time, enum <-> string
        pages/              # login, groups, chat, settings
```

**الـ layers زي ما في الـ CLAUDE.md بتاعك:**
- الـ handlers مابتلمسش الـ DB.
- الـ services مابتشوفش `Request` ولا `Response`.
- الـ errors بتطلع من الـ services كـ `AppError::NotFound` وغيره، ومكان واحد (`impl IntoResponse for AppError`) بيحوّلها لـ status و envelope.

---

## 5. الـ Data Model

| Collection | الحقول المهمة | Indexes |
|---|---|---|
| `users` | `email` (lowercase)، `password_hash`، `name`، `created_at` | `email` unique |
| `connections` | `owner_id`، `provider` (enum)، `label`، `base_url`، `api_key_enc`، `api_key_hint` (آخر 4 حروف)، `default_model` | `{owner_id, created_at}` |
| `agents` | `owner_id`، `connection_id`، `name`، `name_key` (الاسم lowercase)، `role`، `model`، `system_prompt`، `temperature` | `{owner_id, name_key}` unique، و`connection_id` |
| `groups` | `owner_id`، `name`، `mode` (`mention_only` / `lead_review`)، `lead_agent_id`، `max_agent_turns` (default 6)، `agent_turns_since_human`، `paused`، `last_seq`، `members: [agent_id]` | `owner_id` |
| `messages` | `group_id`، `seq`، `author_kind` (user \| agent)، `author_id`، `content`، `mentions`، `reply_to_seq`، `status` (`streaming` / `done` / `error`)، `op_key` | `{group_id, seq}` unique، و`{group_id, author_id, op_key}` unique partial |

**قواعد اتطبقت:**
- الـ group فيه 10 agents بالكتير، والـ add بيحصل في update واحد مشروط، فالحد مايتعدّاش حتى مع طلبات متوازية.
- `lead_review` محتاج lead يكون member. الـ lead ماينفعش يتشال من الـ group ولا يتمسح وهو lead.
- الـ group بيتعمل `mention_only` الأول، وبعد ما تضيف agents تقدر تحوّله `lead_review`.
- اسم الـ agent من `[A-Za-z0-9_-]{1,32}` علشان الـ `@mention` يتقري صح. `bob@example.com` مش بيتحسب mention.
- الـ connection اللي agents بتستخدمه ماينفعش يتمسح (409).

**الـ API keys:**
- بتتعمل encrypt بـ AES-256-GCM، والـ master key جاي من `ENCRYPTION_KEY` في الـ env.
- عمرها ما ترجع للـ client. الـ UI بيشوف `api_key_hint` بس (`…a1b2`).
- لو الـ DB اتسربت، الـ keys مش هتبقى مقروءة من غير الـ env.

---

## 6. ربط المساعدين (Providers)

trait واحد، وimplementation لكل **شكل API**، مش لكل شركة:

```rust
#[async_trait]
trait LlmProvider {
    async fn chat_stream(&self, req: ChatRequest) -> Result<BoxStream<'static, Result<Delta>>, ProviderError>;
}
```

| Adapter | بيغطّي |
|---|---|
| `OpenAiCompatible` | ChatGPT / OpenAI، OpenRouter، Groq، Mistral، DeepSeek، Together، **Ollama محلي**، LM Studio، وأي خدمة بتقدّم `/v1/chat/completions` |
| `Anthropic` | Claude (Messages API الأصلي، بـ `x-api-key`) |
| `Gemini` | Google Gemini (الـ API الأصلي، أو endpoint الـ OpenAI-compatible بتاعهم) |
| **"انستنكت، هايف، ميوز"** | ⏳ مستني أعرف هما إيه. لو بيقدّموا OpenAI-compatible API هيدخلوا تحت أول adapter من غير كود جديد. لو لأ، هنعمل adapter ليهم |

- **OpenRouter** لوحده بيدّيك مئات الموديلات بـ key واحد، وفيه موديلات مجانية. ده أسهل بداية لو عايز تجرّب كتير من غير ما تدفع.
- كل adapter ليه timeout، وretry على 429 و5xx، وحد أقصى للـ tokens.
- الأخطاء بتتحوّل لـ `ProviderError` موحّد، ورسالة الـ agent بتتعلّم `status: error` في الشات بدل ما السيرفر يقع.

---

## 7. قواعد الـ Turns (الـ Orchestrator)

- **الـ agent عمره ما ياخد رسالته هو كشغل.**
- `mention_only`: الـ agent بيرد بس لو اتعمل له mention.
- `lead_review`: رسالة اليوزر بتروح للـ lead. الـ lead بيعمل mention للي عايزهم، وردودهم بترجع للـ lead.
- **الـ turn limit atomic:** في update واحد، بشرط `paused: false` و `agent_turns_since_human < max_agent_turns`، بنعمل `$inc` للـ turns والـ seq مع بعض. لو الشرط فشل يبقى `409 GROUP_PAUSED` أو `409 TURN_LIMIT_REACHED`.
- رسالة اليوزر بترجّع العدّاد لـ 0. والـ pause بيوقف الـ agents بس، واليوزر يقدر يكتب عادي.
- **الـ idempotency:** كل رد بياخد `op_key = agent:group:trigger_seq`، فلو السيرفر عمل restart وسط الشغل، الرد مش هيتكرر.
- **الـ streaming:** الرسالة بتتعمل بـ `status: streaming`، والـ deltas بتتبعت على SSE وهي بتتكتب، وفي الآخر بتتحفظ `done`.
- **رسايل الشات untrusted data.** بتدخل الـ prompt جوه delimiters واضحة، والـ agents مالهمش أي tools.

---

## 8. الـ API (مختصر)

Envelope: `{ success: true, data }` و `{ success: false, error: { code, message, details? } }`

```
GET    /health
POST   /api/auth/register        201
POST   /api/auth/login           200 (sets httpOnly cookie)
POST   /api/auth/logout          204
GET    /api/auth/me              200 / 401

POST   /api/connections          201      GET /api/connections
DELETE /api/connections/:id 204 / 409 لو agents بتستخدمه
POST   /api/connections/:id/test   200 (probe حقيقي؛ 429 مع cooldown 5s لكل connection)
POST   /api/agents               201      GET/PATCH/DELETE /api/agents/:id
POST   /api/groups               201      GET /api/groups, /api/groups/:id
POST   /api/groups/:id/members   201      DELETE /api/groups/:id/members/:agentId 204
POST   /api/groups/:id/pause     200      POST /api/groups/:id/resume 200
POST   /api/groups/:id/messages  201 / 200 on opKey replay
GET    /api/groups/:id/messages?after_seq=&limit=
GET    /api/groups/:id/events    SSE (message.created, message.delta, message.done, group.updated؛ Last-Event-ID replay)
```

- الـ lists بتاخد `?page=&limit=` (أقصى limit 100)، وبترجع `meta: { page, limit, total, pages }`.
- أي query param مش معروف بيرجع 400.
- الـ ids الغلط 400، والمش موجود 404، وبتاع حد تاني 403.
- أي `/api/...` مش موجود بيرجع JSON 404، ومايوصلش للـ web app أبداً.

---

## 9. الـ Security Checklist

- [x] الـ passwords بـ argon2، وعمرها ما تتعمل log ولا ترجع للـ client
- [x] نفس الـ error والـ timing للإيميل الغلط والباسورد الغلط (dummy hash لما الـ user مايكونش موجود)
- [x] الـ JWT متثبت على HS256، وليه `exp`، وجوه cookie بـ `HttpOnly` و`SameSite=Strict`، و`Secure` في production
- [x] السيرفر يقع وقت الـ boot لو `JWT_SECRET` أقل من 32 حرف، أو `ENCRYPTION_KEY` مش 32 byte، أو `MONGODB_URI` مش موجود
- [x] كل body فيه `deny_unknown_fields` + validator، والـ ObjectId بيتعمله parse مش بيتاخد كـ string خام
- [x] الـ authorization في الـ services (owner check)
- [x] rate limit على auth، وعلى إرسال الرسايل
- [x] الـ provider keys encrypted، ومش بتظهر في responses (الـ logs هتتراجع تاني في Phase 3 لما نبدأ نفك الـ encryption)
- [x] errors الـ 500 مابترجعش أي تفاصيل داخلية، وبتتعمل log مع الـ request id
- [x] الـ proxy headers (`X-Forwarded-For`) بتتاخد بس لما نكون ورا Render
- [x] `.env` في `.gitignore`
- [x] الـ secrets في الـ config ملفوفة في `Secret<T>`، فأي `{:?}` بيطبع `[redacted]`
- [x] Security headers على كل response: `X-Content-Type-Options: nosniff`، و`X-Frame-Options: DENY`، و`Referrer-Policy: same-origin`
- [x] CSRF: الـ cookie بـ `SameSite=Strict`، والـ endpoints بتقبل JSON بس
- [ ] Content-Security-Policy للـ web app (محتاجة `wasm-unsafe-eval`، وتتظبط بعد ما Phase 2 تشتغل)
- [ ] SSRF: منع `base_url` من العناوين الداخلية (قبل أي استخدام لأكتر من user)

---

## 10. الـ Phases

### Phase 0 — الأساس ✅
- Cargo workspace (`shared`، `server`)، و`docker-compose.yml` لـ Mongo محلي
- `config.rs` بيعمل fail fast، و`AppError` + envelope، و`/health`، وtracing + request id
- `users` + register / login / logout / me، وargon2، وJWT cookie
- **Tests:** register 201، والإيميل المتكرر 409، والـ login الصح 200 ومعاه cookie، والإيميل الغلط والباسورد الغلط بنفس الـ 401، و`password_hash` مابيرجعش، والحقول الزيادة 400، و`/me` من غير توكن 401، والتوكن بـ alg غلط أو expired 401، والـ config الناقص يقع
- **الحالة:** ✅ اتعمل كله. `cargo clippy -D warnings` نضيف.
- **Rate limit:** ✅ على login والـ register (5 محاولات وبعدين واحدة كل 12 ثانية) وعلى إرسال الرسايل، وبيرجع 429 ومعاه `Retry-After`

### Phase 1 — Connections، Agents، Groups، Messages ✅
- الـ connections: الـ key بيتعمله encrypt بـ AES-256-GCM، والـ UI بيشوف `api_key_hint` بس. الـ connection اللي agents بتستخدمه ماينفعش يتمسح (409)
- الـ agents: الاسم unique لكل user من غير ما يفرق capital وsmall، والحروف المسموحة هي اللي تنفع في الـ `@mention` بس
- الـ groups والـ members: add atomic (مش مكرر، ومش أكتر من 10)، وقواعد الـ lead (لازم يبقى member، ومايتشالش وهو lead)، وpause/resume
- الـ messages: atomic seq، وopKey، والـ mentions بتتحسب في السيرفر وبس للـ members
- **Tests:** 18 integration + 7 unit جداد، وكلهم عدّوا. منهم: non-owner 403 في 8 حالات، و50 رسالة متوازية تطلع 1..50، و10 بنفس الـ opKey يطلع منهم document واحد، و14 add متوازي يدخل منهم 10 بالظبط
- **اتأجل لـ Phase 3:** `POST /api/connections/:id/test`، لأنه محتاج الـ provider adapters
- **مخاطرة متسجلة:** `base_url` جاي من اليوزر، والسيرفر هيكلمه في Phase 3 (SSRF). مقبول لأن التطبيق شخصي، بس قبل أي استخدام لأكتر من user لازم نمنع العناوين الداخلية

### Phase 2 — Web UI (Leptos PWA) ⏳ اتكتبت ولسه ماتعملهاش build
**اللي اتكتب:**
- **Login / Register:** صفحة واحدة بتبدّل بينهم، ولو انت داخل أصلاً بتحوّلك على `/`.
- **Groups:** لستة، وعمل group جديد، ورسالة إرشادية لو مفيش groups.
- **Chat:**
  - الرسايل كـ bubbles، رسايلك يمين وبتاعة الـ agents شمال، وفيها `#seq` والوقت.
  - بتتحدّث كل 3 ثواني (polling مؤقت لحد SSE في Phase 4)، وبتعمل scroll لآخر رسالة لوحدها.
  - Enter بيبعت، وShift+Enter سطر جديد. على الموبايل فيه زرار Send.
  - كل رسالة بتتبعت بـ `op_key` عشوائي، فلو النت قطع وعملت retry مش هتتكرر.
  - زرار Pause/Resume، وعدّاد `turns x/y`، ولوحة Agents: إضافة وشيل members، والـ mode، والـ lead، والـ max turns.
- **Settings:**
  - Connections: اختيار المزوّد، واقتراحات `base_url` (OpenAI وOpenRouter وGroq وOllama). الـ key بيتمسح من الصفحة أول ما يتحفظ.
  - Agents: الـ connection، والاسم، والدور، والموديل، والـ system prompt.
- **الـ Auth في الـ UI:** الصفحات المحمية بتحوّل على `/login` لو مفيش session. الـ cookie httpOnly، فالـ JavaScript عمره ما بيشوف التوكن.
- **PWA:**
  - `manifest.webmanifest` (`display: standalone`)، وicons 192 و512.
  - `sw.js` بيعمل network-first وبيعمل cache للـ shell بس، **وعمره ما بيعمل cache لـ `/api`**.
- **CSS mobile-first:**
  - touch targets 44px.
  - inputs بـ 16px علشان iOS مايعملش zoom.
  - `100dvh`، وsafe-area للـ notch.
  - من 768px التصميم بيوسع للاب.
- **السيرفر (✅ اتعمله build، والـ 45 test لسه بيعدّوا بعد التعديل):**
  - بيقدّم `crates/web/dist`، وأي path مش API بيرجع `index.html`، فالـ refresh على `/groups/123` شغال.
  - الـ `/api/...` الغلط فاضل JSON 404.

**الخطوات اللي فاضلة:**
1. نثبّت Trunk (الأحسن prebuilt binary).
2. `cd crates/web && trunk build`، ونصلّح أخطاء الـ compile (متوقعة في كود Leptos).
3. نشغّل السيرفر ونجرّب في المتصفح بمقاس اللاب ومقاس الموبايل: login، وsettings، وgroup، ونبعت رسالة.

**Trunk إيه؟** أداة بناء الـ UI بتاعة Rust (زي Vite لـ React). بتعمل compile للـ Rust لـ WebAssembly، وبتطلّع الـ JS اللي بيحمّله، وبتصغّر الـ wasm، وبتنسخ الـ CSS والـ icons. كل ده بأمر واحد (`trunk build`) والنتيجة في `dist/`. السيرفر في الـ production مش محتاجه، بيقدّم الملفات الجاهزة بس.

### Phase 3 — Providers + Orchestrator
- الـ adapters: OpenAI-compatible وAnthropic وGemini (والباقي بعد ما نعرفهم)
- الـ orchestrator بقواعد الـ turns، وpause/resume، والـ opKey
- **Tests:** الـ routing rules (pure)، والـ turn limit تحت ضغط متوازي، والـ adapters ضد fake HTTP server

### Phase 4 — Streaming + تجربة الموبايل
- SSE endpoint، والـ deltas وهي بتتكتب، وresume بالـ `Last-Event-ID`
- تحسينات اللمس، والكيبورد، والشاشة الصغيرة

### Phase 5 — External agents (اختياري)
- agent tokens علشان أدوات زي Claude Code أو CLI تدخل الـ group من برا (الفكرة الأصلية بتاعة Pachat)

### Phase 6 — Deploy
- Dockerfile متعدد المراحل، وRender، وAtlas، وCI بـ GitHub Actions

---

## 11. الـ Environment Variables

| Variable | مطلوب | ملاحظة |
|---|---|---|
| `MONGODB_URI` | نعم | |
| `MONGODB_DB` | لا (`agentroom`) | |
| `JWT_SECRET` | نعم | ≥ 32 حرف |
| `JWT_TTL_SECS` | لا (`3600`) | |
| `ENCRYPTION_KEY` | نعم | 32 byte بـ base64 (`openssl rand -base64 32`) |
| `BIND_ADDR` | لا (`0.0.0.0:8080`) | |
| `APP_ENV` | لا (`development`) | `production` بيشغّل `Secure` cookies |
| `TRUST_PROXY` | لا (`false`) | `true` على Render بس. وقتها الـ rate limit بياخد الـ IP من `X-Forwarded-For` |
| `WEB_DIR` | لا (`crates/web/dist`) | مكان الـ UI بعد الـ build. لو مش موجود، السيرفر بيقدّم الـ API بس |
| `RUST_LOG` | لا | `info,agentroom_server=debug` |
| `TEST_MONGODB_URI` | للـ tests بس (`mongodb://localhost:27027`) | كل test بيعمل database لوحده وبيمسحها |

---

## 12. سجل القرارات

| القرار | البديل اللي اترفض | السبب |
|---|---|---|
| **Rust** بدل Node.js + React | Express + React | طلبك. السيرفر نفسه بيشغّل الـ agents كـ tokio tasks من غير worker منفصل |
| **PWA بـ Leptos** للاب والموبايل | Tauri 2، Dioxus، React Native، Capacitor | كود واحد، وتحديث فوري، ومن غير stores. ولو احتجنا native بعدين Tauri يلف نفس الـ UI |
| **MongoDB** فضلت | Postgres، SQLite | إنت عارفه، وAtlas M0 مجاني. وSQLite مش هيعيش على Render free (الـ disk بيتمسح) |
| **httpOnly cookie** بدل توكن في JS | `localStorage` + Bearer | نفس الـ origin، فالـ cookie أأمن قدام XSS ومفيش CORS |
| **AES-GCM للـ API keys** (مش hashing) | تخزينها كنص، أو hashing زي الباسورد | الـ API keys لازم تتفك علشان نكلم المزوّد، فلازم encryption مش hashing |
| **adapter لكل شكل API** | adapter لكل شركة | `OpenAiCompatible` لوحده بيغطّي أغلب المزوّدين |
| **polling كل 3 ثواني** في Phase 2 | SSE من الأول | أبسط، وبيتبدّل بـ SSE في Phase 4 من غير ما نغيّر الـ API |
| **مفيش webhooks للـ agents** | webhooks | الـ agents جوه السيرفر، فمش محتاجين URL عام |
| **default-members** في الـ workspace | build كل الـ crates | الـ web crate بيتبني لـ WebAssembly بـ Trunk، فـ `cargo test` في الـ root بيبني السيرفر بس |

---

## 13. التشغيل محلياً

```bash
docker compose up -d                  # MongoDB on 127.0.0.1:27027
cp .env.example .env                  # set JWT_SECRET (32+ chars) and ENCRYPTION_KEY
openssl rand -base64 32               # paste the output into ENCRYPTION_KEY
cargo test                            # server + shared; needs the Mongo container
cargo run -p agentroom-server         # API on http://localhost:8080
cd crates/web && trunk build          # (after installing Trunk) builds the UI into dist/
```

لما الـ UI يتبني، افتح `http://localhost:8080`. وعلشان تجرّبه على الموبايل في نفس الشبكة، افتح `http://<IP اللاب>:8080` (التثبيت كـ PWA محتاج HTTPS، فده هيشتغل بعد الـ deploy).

---

## 14. طريقة الشغل

- كل phase بتخلص بـ `cargo test` خضرا (والـ output بيتنقل زي ما هو)، وتقرير، وبعدين وقفة للمراجعة.
- Commits صغيرة بـ Conventional Commits. مفيش commit من غير ما تطلبه.
- أي crate جديد بيتكتب ليه محتاجينه وتكلفته إيه.
- `cargo fmt` و`cargo clippy -- -D warnings` قبل كل تقرير.
- إعدادات الـ auto mode عندك بتمنع `curl` و`rm -rf`، فالتجربة اليدوية بتبقى من المتصفح أو من عندك.
