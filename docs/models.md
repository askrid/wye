# Changing models

An app can ask for a name you made up, and the config says which model that is. Moving everyone to a new model is then a change to one line.

```toml wye.toml
[[aliases]]
name = "support-reply"
model = "claude-sonnet-5"
```

The log has both, the name as `requested_model` and the real one as `model`. Rules about who may use which model go by the real name.

## Before the change

A new model can refuse what an old one took, such as a `temperature`. This checks the requests that come in against the model you want next:

```toml wye.toml
[upgrade_check]
targets = ["claude-sonnet-5-5"]
```

Clients notice nothing. `wye report` gets a section with what the new model would refuse, how often, and who sent it:

```
Upgrade issues: requests a target model would reject
  claude-sonnet-5-5        prefill                    3
    from support-bot
  claude-sonnet-5-5        sampling                   3
    from support-bot
```

For a single request, this says what to change:

```bash
wye explain --target-model claude-sonnet-5-5 request.json
```

Wye has rules for Claude's models from 4.6 on, up to Opus 5.6, Sonnet 5.6, Haiku 5.5 and Fable 5.2, and refuses any other name. Wye 0.2 takes every name, but has no rules for Opus 5.6, Sonnet 5.6 and Fable 5.2 yet, and finds nothing wrong with any request for them.

The rules look at single fields, so a request that breaks none of them can still be refused. Opus 5.6, Sonnet 5.6 and Fable 5.2, for example, answer 400 when an app [changes earlier messages](https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks#outcomes) of a conversation with thinking in it.

## A few first

```toml wye.toml
[[aliases]]
name = "support-reply"
model = "claude-sonnet-5"
when = [{ subjects = ["support-bot-canary"], model = "claude-sonnet-5-5" }]
```

`subjects` are the names in the tokens, so this works only with [tokens](teams.md). A name can end in `*` to match everything that starts the same way. When the new model has done well, change `model` and take out `when`.

## With Claude Code

Claude Code knows what a model can do from Anthropic's name for it. To send a name of yours instead, map it in Claude Code's settings:

```json ~/.claude/settings.json
{ "modelOverrides": { "claude-opus-5-5": "claude-coding" } }
```

Whoever picks Opus 5.5 then asks the gateway for `claude-coding`.

## A list of models

The gateway answers `/v1/models` with the models you put in the config, and with your own names:

```toml wye.toml
[discovery]
models = [{ id = "claude-opus-5-6", display_name = "Opus 5.6" }]
```

Claude Code adds them to its `/model` list if you set `CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY=1` for it. It shows only those with `claude` or `anthropic` in their names. OpenAI's SDKs can read the list from Wye 0.3 on.
