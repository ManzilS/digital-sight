# Running the agent on cloud models

The agent talks to any OpenAI-compatible chat endpoint. Local models (LM Studio on
`127.0.0.1:1234`) stay the default; a cloud model is picked by putting the provider in front of
its name:

| Model reference | Goes to | Key from |
|---|---|---|
| `google/gemma-4-e4b` | local server (`SIGHT_LLM_URL`, default `http://127.0.0.1:1234/v1`) | none |
| `openrouter:google/gemini-2.5-flash` | `https://openrouter.ai/api/v1` | `OPENROUTER_API_KEY` |
| `nanogpt:mistralai/mistral-5-flash` | `https://api.nano-gpt.com/api/v1`, or `NANOGPT_BASE_URL` (`https://nano-gpt.com/api/subscription/v1` uses the subscription only) | `NANOGPT_API_KEY` |
| `openai:gpt-4.1-mini` | `https://api.openai.com/v1` | `OPENAI_API_KEY` |

The name after the prefix is the provider's own model id (for OpenRouter, the id shown on the
model's page, e.g. `anthropic/claude-sonnet-4.5`). Code: [`hand/tools/sight_agent/llm_providers.py`](../tools/sight_agent/llm_providers.py).

## Setting the key

Keys are read from environment variables only. Never put one in a file inside this repository.

```powershell
# This PowerShell window only (gone when you close it):
$env:OPENROUTER_API_KEY = Read-Host -MaskInput "OpenRouter key"
```

```powershell
# Or keep it for your Windows user account (new windows pick it up):
[Environment]::SetEnvironmentVariable("OPENROUTER_API_KEY", (Read-Host -MaskInput "OpenRouter key"), "User")
```

What the code does with it: reads it at request time, sends it only in the `Authorization`
header, only over HTTPS (or to a loopback address), never writes it to logs, transcripts or
results, and replaces it with `[REDACTED]` in any error text it passes on. A test fails if
anything that looks like an OpenRouter or OpenAI key is ever committed.

Setting a spending limit on the key in the OpenRouter dashboard is a good idea before running
the benchmark across many models.

## Using it

```powershell
# One goal from the command line
python hand/tools/sight_agent/sight_agent.py --model openrouter:google/gemini-2.5-flash --goal "..."

# The assistant benchmark, local and cloud models side by side
python hand/tools/assistant_bench/bench.py --models google/gemma-4-e4b openrouter:google/gemini-2.5-flash

# The web benchmark
python hand/tools/web_bench/run.py --split holdout --models openrouter:google/gemini-2.5-flash
```

In Cue, cloud models appear in the model picker only if you list them and their key is set:

```powershell
$env:CUE_CLOUD_MODELS = "openrouter:google/gemini-2.5-flash,openrouter:openai/gpt-4.1-mini"
.\start-cue.ps1
```

Cue refuses any cloud model that is not on that list, and never picks a cloud model by default.

## What leaves your computer

For every step, the agent sends the provider the goal, its step history and the eye's text
description of the screen (labels, text and layout of the elements it found). By default no
screenshot is sent. **With `SIGHT_PICTURE=on` or `only` (or `start-cue.ps1 -Picture`) a JPEG of the
screen, or of the window it works in, goes to the provider at every step as well.** The newer
scores in the README were made that way. Anything visible on screen while the agent runs (an open email, a document, a
notification) can end up in that text or picture. Run cloud models on a screen with nothing private on
it, or use a local model. Each provider's data policy applies; on OpenRouter you can restrict
routing to providers that don't train on or retain prompts in your account's privacy settings.

## Notes

- Structured output: the agent asks for a JSON schema (`response_format`). Models or routes that
  reject it are retried once without the schema, as with local models.
- Cloud calls retry rate limits (429) and upstream errors (5xx) up to 4 times with backoff,
  honouring `Retry-After`. Local calls don't retry.
- The benchmarks record token counts and, on OpenRouter, the reported cost per run.
- `OPENROUTER_BASE_URL` / `OPENAI_BASE_URL` point a provider elsewhere (an HTTPS gateway).
- The desktop Notepad benchmark (`hand/tools/agent_bench/run.py`) manages models through LM
  Studio's `lms` tool, so it stays local-only.
