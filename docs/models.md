# Changing models

Your app can ask for a model by a name you chose, and the config says which model that is. Moving everyone to a new model is then a change to one line.

```toml wye.toml
[[aliases]]
name = "support-reply"
model = "claude-sonnet-5"
```

The log keeps both names, yours as `requested_model` and the real one as `model`. The rules about who may use which model go by the real name.

## Before the change

A newer model can refuse something that the older one accepted, such as a `temperature`. If you name the model you would like to move to, Wye checks each request that comes in against it:

```toml wye.toml
[upgrade_check]
targets = ["claude-sonnet-5-5"]
```

The requests themselves go through as before. `wye report` then has a section that says what the new model would refuse, how often that came up, and who sent it:

```
Upgrade issues: requests a target model would reject
  claude-sonnet-5-5        prefill                    3
    from support-bot
  claude-sonnet-5-5        sampling                   3
    from support-bot
```

If you have a request in a file, this tells you what to change in it:

```bash
wye explain --target-model claude-sonnet-5-5 request.json
```

Wye has rules for Claude's models from 4.6 up to Opus 5.6, Sonnet 5.6, Haiku 5.5 and Fable 5.2, and it refuses any other name here. Wye 0.2 takes every name. It has no rules for Opus 5.6, Sonnet 5.6 and Fable 5.2 yet, so it finds nothing wrong with any request for them.

I took the rules from Anthropic's documentation, and each of them looks at one field. A request that breaks none of them can still be refused. Opus 5.6, Sonnet 5.6 and Fable 5.2, for example, answer 400 when an app [changes earlier messages](https://platform.claude.com/docs/en/build-with-claude/preserved-thinking/prefix-checks#outcomes) of a conversation with thinking in it.

## Starting with a few

You can let one client use the new model before the others:

```toml wye.toml
[[aliases]]
name = "support-reply"
model = "claude-sonnet-5"
when = [{ subjects = ["support-bot-canary"], model = "claude-sonnet-5-5" }]
```

`subjects` are the names in the tokens, so this works only with [tokens](teams.md). A name that ends in `*` stands for all names that begin the same way. When the new model has done well, change `model` and remove `when`.

## With Claude Code

Claude Code works out what a model can do from Anthropic's name for it. If you want it to send a name of your own instead, you can map one to the other in its settings:

```json ~/.claude/settings.json
{ "modelOverrides": { "claude-opus-5-5": "claude-coding" } }
```

Whoever picks Opus 5.5 then asks the gateway for `claude-coding`.

## A list of models

A program that asks the gateway for `/v1/models` gets the models you put in the config, together with your own names:

```toml wye.toml
[discovery]
models = [{ id = "claude-opus-5-6", display_name = "Opus 5.6" }]
```

Without this list, the provider answers with its own, unless the gateway has [tokens](tokens.md). Then the program gets a 404. Wye 0.2 answers 404 in both cases.

Claude Code adds them to its `/model` list if you set `CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY=1` for it. It shows only those with `claude` or `anthropic` in their names. From Wye 0.3 on, OpenAI's SDKs can read this list too.
