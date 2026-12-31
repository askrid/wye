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

Wye 0.2 knows the rules of models up to Opus 5.5, Sonnet 5.5, Haiku 5.5 and Fable 5.1. For any other name, including Opus 5.6 and Sonnet 5.6, it finds nothing wrong, whatever the request says.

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
