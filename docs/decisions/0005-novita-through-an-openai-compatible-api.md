---
status: accepted
date: 2026-12-21
decision-makers: the owner (leixdd)
---

# Call the model through an OpenAI-compatible API, Novita by default

## Context and Problem Statement

The reviewer needs a chat model. The owner uses Novita in the marketing harness and wants other providers (OpenRouter, Gemini, others) to stay possible.

## Considered Options

- One `ChatModel` trait with an OpenAI-compatible implementation; the provider is a URL, a model name and a key
- A Novita-specific client
- One client per provider

## Decision Outcome

Chosen option: the trait with an OpenAI-compatible implementation, defaulting to Novita's endpoint and the model the marketing harness uses (`deepseek/deepseek-v4.1-flash`).

### Consequences

- Good: Another provider is `--llm-url`, `--model` and `REVIEWER_API_KEY`; no code changes.
- Good: Nothing outside `src/platform/provider.rs` names a provider.
- Bad: Provider features outside the OpenAI chat API are not used, including Novita's decision endpoint that the marketing harness uses for its checks.

## More Information

The owner mentioned wanting a decision model to choose a repository's default review standards. That is not built: stacks are detected from manifests and file names without a model (record 0006).
