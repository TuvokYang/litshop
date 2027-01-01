# Model catalog source record (2026-12-31 UTC)

The initial `crates/litshop-model-catalog/data/catalog-v1.json` catalog was
checked against the public official API documentation on **2026-12-31**.
These are direct service references, not measured ACP capabilities, account
entitlements, agent configuration, or evidence of a working live connection.
The JSON is a versioned bootstrap input for SQLite, not the runtime store.
No account, subscription, profile, private endpoint, or credential is included.
No inference is made from a model-name prefix. Older or unverified model IDs
not present in this seed remain unknown.

## Interpretation

- Standard paid direct API text/model token rates only, in USD per 1M tokens,
  encoded as integer currency micros in price rows. Batch, Fast, Flex, free
  tiers, subscriptions, quotas, taxes, per-tool charges, modality-dependent
  charges and independently billed services are not equivalent time/context
  tiers. The estimates cannot constitute an actual ACP bill.
- The pricing axes are total input length and local daily time/weekday (when
  documented). Context ranges are half-open integer token intervals.
- Unknown means null or absent; zero is not substituted for unknown. Distinct
  cache-write TTLs cannot be represented as a single price, so their factual
  rates are retained as **reference-only** offer parameters. No calculator
  should consume these as a default rate or choose one implicitly.
- Capability booleans describe documented inputs, outputs or direct API
  functions. Provider implementation of image generation, video analysis,
  URL retrieval, MCP or computer-use tools is **not** evidence of a raw
  modality or tool capability negotiated over ACP.
- Shared context limits and independent input/output limits are distinct.
  When separate maxima are not stated, they remain unknown.

## OpenAI

Official [API entry point](https://developers.openai.com/api/docs/quickstart),
[pricing](https://developers.openai.com/api/docs/pricing), and
[prompt-cache usage](https://developers.openai.com/api/docs/guides/prompt-caching).
The documented Responses usage counts ordinary input, reads, and writes within
the input total; this is a property of that direct API, not a statement about
an ACP report.

| Model | Context | Max input | Max output | Source |
| --- | ---: | ---: | ---: | --- |
| GPT-6.3 Astra | 1,050,000 | 922,000 | 128,000 | [model](https://developers.openai.com/api/docs/models/gpt-6.3-astra) |
| GPT-6.2 Astra | 1,050,000 | 922,000 | 128,000 | [model](https://developers.openai.com/api/docs/models/gpt-6.2-astra) |
| GPT-6.2 Sol | 1,050,000 | 922,000 | 128,000 | [model](https://developers.openai.com/api/docs/models/gpt-6.2-sol) |
| GPT-5.3-Codex (deprecated) | 400,000 | unknown | 128,000 | [model](https://developers.openai.com/api/docs/models/gpt-5.3-codex) |

For the three GPT-6 entries, requests exceeding 272,000 total input tokens
switch to the documented higher rates for the entire request. 272,000 itself
belongs to the short tier. Their 30-minute and 12-hour cache-write prices
differ. The seed retains both as reference metadata and leaves the generic
cache-write meter unknown. GPT-6.3 Astra accepts audio directly; its video
analysis is a Responses tool rather than a direct video input modality.
The GPT-5.3-Codex entry preserves a deprecated direct API identity solely as a
historical reference, not a recommendation to launch it.

The [GPT-Transcribe](https://developers.openai.com/api/docs/models/gpt-transcribe)
ASR model is billed by audio duration and has no documented token-window
capacity on that page. The
[GPT-Realtime-2.1 mini](https://developers.openai.com/api/docs/models/gpt-realtime-2.1-mini)
voice model has a 128,000-token context and 32,000-token output cap, but its
text, image and audio input/output prices differ. The
[speech guide](https://developers.openai.com/api/docs/guides/text-to-speech)
identifies the Realtime model as a migration path for speech synthesis. Both
speech offers have null generic token rates; no modality conversion is assumed.

## Google

[Gemini API entry point](https://aistudio.google.com/docs/get-started),
[Gemini 4 Carbon](https://aistudio.google.com/docs/models/gemini-4-carbon),
[Gemini 4 Neon](https://aistudio.google.com/docs/models/gemini-4-neon),
[Gemini Helium](https://aistudio.google.com/docs/models/gemini-helium),
[pricing](https://aistudio.google.com/docs/pricing).

These three models document a 1,048,576-token common input/output budget.
65,536 is the ordinary per-request output limit; long decode can use a larger
share of the combined context, whose upper bound is 1,048,576. The latter is
recorded as the documented upper bound, with the default limit and requirement
in model parameters. This is not a guarantee of that output size through ACP.
The model pages document text, images, audio, video and documents as inputs,
and text output. Google URL context and Search grounding are provider tools,
not general application network permission. Pricing includes reasoning output
tokens. Only implicit context caching is supported for these entries.
A scheduled future cache-write billing revision is not applied to this seed.

[Gemini 3.8 Flash TTS](https://aistudio.google.com/docs/models/gemini-3.8-flash-tts)
explicitly documents text input, audio output, 8,192 input tokens and 16,384
output tokens for API serving, and requires the v1beta speech features.
No combined context is inferred, and speech pricing is not converted into the
generic four token meters.

## Anthropic

[API overview](https://platform.claude.com/docs/en/api/overview),
[model overview](https://platform.claude.com/docs/en/models/overview),
[pricing](https://platform.claude.com/docs/en/about-claude/pricing),
[prompt-cache accounting](https://platform.claude.com/docs/en/build-with-claude/prompt-caching)
and [web fetch](https://platform.claude.com/docs/en/agents-and-tools/tool-use/web-fetch-tool).

The four exact current IDs in the seed are Claude Fable 5.2, Opus 5.6,
Sonnet 5.6 and Haiku 5.5. Their shared context is 1M and max output 128K.
The provider-reported ordinary input count excludes read and write portions.
For Haiku 5.5, input prompts up to and including 100,000 tokens have a different
price from larger prompts. Prompt-cache writes vary by the 5-minute versus
1-hour lifetime for all four models, so no single write rate is selected.
Web fetch is a provider server tool; actual availability and permitted use
remain separate runtime decisions.

## DeepSeek

[Model and service pricing](https://api-docs.deepseek.com/quick_start/pricing/),
[chat-completion usage](https://api-docs.deepseek.com/api/create-chat-completion/),
[application API overview](https://api-docs.deepseek.com/news/news261113/),
[web fetch](https://api-docs.deepseek.com/guides/fetch/),
[ASR](https://api-docs.deepseek.com/guides/asr/) and
[TTS](https://api-docs.deepseek.com/guides/tts/).

The `deepseek-flash` offer currently resolves to DeepSeek-V4.1-Flash-1214;
`deepseek-v4-pro` resolves to DeepSeek-V4-Pro-0813. Their documented 1M
context and 384K output limits are retained. The provider documents separate
OpenAI-compatible and Anthropic-compatible base URLs; both are offers for the
same two model identities. Only the OpenAI-compatible chat completion usage
contract is tagged inclusive because its official schema explicitly defines
the prompt count as the sum of cache hits and misses. Legacy Flash aliases
are retained as metadata rather than fabricated new models.

The peak schedule is Monday-Friday, 01:00–04:00 and 06:00–10:00 UTC,
**excluding Chinese public holidays**. Non-peak weekday windows and weekends
are unconditionally off-peak. The catalog does not have a holiday-calendar
dimension; the two potentially peak windows therefore have null rates.
Exact conditional peak/off-peak values remain in reference-only metadata.
No ordinary weekday is implicitly assumed to be a non-holiday. The
23:59→00:00 boundary uses a half-open local interval.

DeepSeek provides standalone TTS and ASR service endpoints, not separate model
IDs in these documents. Offer parameters link to their exact endpoint
documentation, limits and charging units rather than asserting that the
LLMs themselves transcribe or synthesize. ASR is charged by duration and TTS
by characters; neither has a generic token price. The documented promotional
service rates are labeled as limited-time reference values. The Flash
application API supports web tools; this does not grant them in Litshop.

## Verification and maintenance

Check exact model IDs, source links, units, time-zone rules and capabilities
against the vendor docs for each catalog revision. Only the catalog
initializer should seed an empty database, leaving owner updates intact.
A future provider adapter may use a direct API usage contract only when it
has actually established that protocol; ACP input/context/settings
negotiated at runtime take precedence over this supplemental catalog.

## Saved ACP model-selection reference acceptance (Alpha.85 baseline)

The same exact model selector aliases used by the live category-less ACP
projection now include `modelSelection` and `model_selection` for **saved**
profile reference lookup, in addition to `model`, `model_id`, and `modelId`.
A saved choice remains reference information, not negotiation. Conflicting
aliases, opaque values, or an opaque live current selector never trigger a
guessed catalog match. Actual live context remains authoritative; no provider
price or endpoint is inferred from a model name.

The normally merged local candidate
`2b5bd3f99314a3d7441cfd2dc66a9a1bc742490d` (tree
`65c14ada714dde4abd2a7f46ca984e56e046a9d6`), containing the exact source
change `fe0ea5e3a5c1fe61121d2cef2edd3a9340e42b26`, passed the locked
`litshop-plugins` projection test suite **9/9** (36.44 s build; 0.05 s tests).
The new test exercises an actual temporary registry save/load and the actual
bundled SQLite catalog, plus controlled negotiated live model evidence.
It does not contact a commercial API or measure a real account.

Previously retained actual local acceptance: model catalog **17/17** (including
SQLite seed, atomic full/patch update, stale and digest refusal, two-axis tariff
boundary selection), and controlled ACP runtime **7/7** (including exact
advertised capacity controls, quota, context breakdown and one-use cache change
advisory). No online update transport, real account quota, or Windows physical
acceptance is implied.
