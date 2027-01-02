# Providers

A provider is an `[[upstreams]]` entry in the config, with its address and a key. It gets the requests of the API it speaks, Anthropic's or OpenAI's. Without any entry, Wye uses Anthropic and OpenAI themselves.

## Other services

Many other services have the API of Anthropic or OpenAI, and so do programs that run models on your own machine. As `provider`, write the company whose API it is, and as `base_url` the address that the service gives for that company's SDK.

```toml wye.toml
# OpenRouter, for clients that speak OpenAI's API
[[upstreams]]
provider = "openai"
base_url = "https://openrouter.ai/api/v1"
provider_key = { env = "OPENROUTER_API_KEY" }

# Ollama, for clients that speak Anthropic's API
[[upstreams]]
provider = "anthropic"
base_url = "http://localhost:11434"
```

A provider on the gateway's own machine needs no key. For any other, `provider_key = "caller"` passes on the key that the client sends.

On Azure, Claude is `provider = "anthropic"` at `https://<resource>.services.ai.azure.com/anthropic`, and OpenAI's models are `provider = "openai"` at `https://<resource>.openai.azure.com/openai/v1`. Requests there name your deployment, which can have another name than its model.

Wye doesn't translate one API into the other, so an agent needs a provider with an API it speaks. It also has to ask for a model by the name the service has for it, or by [one of yours](models.md) that stands for it. If the service only puts something in front of the usual name, `model_prefix` does the same. With `model_prefix = "openai/"`, a request for `gpt-6.3-astra` asks OpenRouter for `openai/gpt-6.3-astra`.

`wye check`, or `wye doctor` in Wye 0.2, finds a wrong address if the service answers 404 there. Most do, but DeepSeek, for one, answers 401 to everything.

Wye 0.2 has no `model_prefix`, and wants an address for OpenAI's API without the `/v1`. It can't use one with another version, such as Z.ai's `/v4`, or a provider without a key.

## Models from several providers

Several providers can serve one API, and `models` says which of them gets a request.

```toml wye.toml
# Claude with your own login, Qwen on this machine
[[upstreams]]
provider = "anthropic"

[[upstreams]]
id = "ollama"
provider = "anthropic"
base_url = "http://localhost:11434"
models = ["qwen3*"]
```

`wye run claude --model qwen3:8b` then talks to Ollama, and every other model goes to Anthropic. In `models`, a name can end in `*`, which stands for whatever follows. A provider without `models` gets what no other one lists. If each has a list and the model is on none, Wye answers 404.

Requests that name no model, such as those for files and batches, all go to one provider, where the next one finds what the last one stored. It's the first without `models`, or if each has a list, the first of all.

Claude Code assumes a context window of a million tokens for a model it doesn't know. [Tell it the real size](https://code.claude.com/docs/en/model-config#correct-the-window-for-a-gateway-or-custom-model-id).

What goes to Ollama stays there. If it can't answer, Wye doesn't send the request to Anthropic instead, and Ollama never gets your login.

The `models` of a provider only decide where a request goes. What callers may use is set by [`models` under `[auth]`](tokens.md#models).

Wye 0.2 doesn't have this. There, each provider has to serve every model you use with its API.

## A second provider for bad days

When a provider turns a request away, Wye can send it to another one that serves the same model, and the client sees only the answer. Each needs an API key. A subscription can't move, because a Claude login works only at Anthropic.

```toml wye.toml
[[upstreams]]
provider = "anthropic"
provider_key = { env = "ANTHROPIC_API_KEY" }

[[upstreams]]
id = "aws"
provider = "claude-platform-aws"
base_url = "https://aws-external-anthropic.us-west-2.api.aws"
workspace_id = "wrkspc_01AbCdEf23GhIj"
provider_key = { env = "CLAUDE_PLATFORM_AWS_KEY" }
standby = true               # only when the first can't take a request
```

A request moves when the first provider answers 429 or 529 or can't be reached, and only before any of the answer has gone to the client. Other errors go back to the client as they came, because the provider may have started on the request. Claude Code and the SDKs try such a request again by themselves.

Requests over 8 MiB don't move either. Wye would have to keep a copy of the whole body to send it again.

A standby with `models` stands in for those and no others.

In the log, `upstream` names the provider that answered, or the last one tried, and `failovers` lists the providers that didn't take the request.

## What counts as a second provider

Anthropic sets rate limits per organization, so a second key from the same organization runs into the same limit. You need another organization or another platform. Claude Platform on AWS is run by Anthropic, has the same models, and has [capacity of its own](https://platform.claude.com/docs/en/build-with-claude/claude-platform-on-aws). A new account there starts with the lowest rate limits, so it helps to ask for higher ones before you need them. Bedrock and [Vertex AI](#claude-on-google-cloud) count too, but don't have everything that Anthropic's own API has.

## What a session loses when it moves

- The prompt cache belongs to one account, so the turn that moves pays for its whole context again. The next turn goes back to the first provider.
- Opus 5.6, Sonnet 5.6, Sonnet 5.5, Haiku 5.5 and Fable 5.2 can read their own earlier thinking only in the account that wrote it. Another account answers [without it](https://platform.claude.com/docs/en/build-with-claude/preserved-thinking#account-bound-thinking).
- Claude Code [can get a 403](https://platform.claude.com/docs/en/build-with-claude/preserved-thinking#another-organization-403) when a conversation goes on in another organization, and an account at Claude Platform on AWS always has an organization of its own. If you get that error, send the prompt again once Anthropic takes requests, or start a new session.
- OpenAI can store a conversation. If its first turn went to the second account, later turns that name it with `previous_response_id` go back to the first and get a 404. Use a single OpenAI upstream for apps that do this.
- An uploaded file is in one account too, and a request that names it fails at any other. Apps that use files need a single upstream for each API.

I have tested such moves only against servers of my own, and never with two real accounts, so try one yourself before you rely on it.

## Sharing sessions between providers

Without `standby`, the providers of a model share its sessions, and `weight = 3` gives one of them three times as many. A session stays with its provider, which keeps its prompt cache in use. Wye goes by the session id that [the agent sends](coding-agents.md#what-the-log-says), or else by the name in the token. Requests with neither all go to the same provider.

This shows which one a session gets. In Wye 0.2, it's `--session <id>` instead of the header:

```bash
wye explain -H 'x-session-id: <id>' request.json
```

When you add or remove a provider, or change its `id`, `models` or `weight`, some sessions move to another one, and each pays for its whole context again. For 400,000 tokens of Opus 5.6 that's $2.00 to $3.20, where reading them from the cache costs $0.08.

## A key from a command

A key doesn't have to be in a file. Wye can run a command that prints it, such as one that asks the keychain of your Mac. Copy the key, and this puts it into the keychain:

```bash
security add-generic-password -a "$USER" -s wye-claude -w "$(pbpaste)"
```

```toml ~/.wye/wye.toml
[[upstreams]]
provider = "anthropic"
provider_key = { command = "security find-generic-password -s wye-claude -w" }
```

With `-w` alone, the first command asks for the key instead, but keeps only 128 characters of it, and OpenAI's keys are longer. On Linux, [`secret-tool`](https://manpages.debian.org/bookworm/libsecret-tools/secret-tool.1.en.html) reads the keyring of your desktop, though I haven't tried it with Wye.

Some keys expire after a while. For those, `every` says how often Wye runs the command again, and the gateway goes on with the new key. AWS has [a Python package](https://docs.aws.amazon.com/bedrock/latest/userguide/api-keys-generate.html#api-keys-generate-short-term) that makes a key for Bedrock from the AWS credentials on your machine. I've tried this with made-up credentials and a mock of Bedrock, not with a real account yet:

```toml wye.toml
[[upstreams]]
provider = "bedrock"
base_url = "https://bedrock-runtime.us-west-2.amazonaws.com/anthropic"
model_prefix = "us.anthropic."
provider_key = { command = "/opt/venv/bin/python key.py", every = "4m" }
```

```python key.py
from aws_bedrock_token_generator import provide_token

print(provide_token(region="us-west-2"))
```

[Another package](https://github.com/aws/token-generator-for-aws-external-anthropic-python) makes keys for Claude Platform on AWS. Such a key expires together with the credentials it was made from, so a new one every four minutes is in time. If Wye itself runs at AWS, it [needs no command](#claude-on-aws) for this.

The command runs in `sh`, in the folder of the config, and has a minute to end. Wye looks for programs in `/usr/local/bin`, `/opt/homebrew/bin` and the system's own folders, so any other needs its whole path, like the Python above. A gateway in the background doesn't have your shell's variables, so write those that the command needs in front of it, as in `AWS_PROFILE=work`. The container image has no shell, so a key there comes from a variable or a file, or from the cloud it runs in, [AWS](#claude-on-aws) or [Google's](#claude-on-google-cloud).

If the command fails while the gateway runs, the old key stays in use and Wye tries again after a minute. The gateway's messages say why. `wye check` runs the command too, and tells you whether it printed a key. Wye 0.2 takes a key only from a variable or a file.

## Extra headers

Another gateway between Wye and the provider may need a header besides the key. `headers` adds one to every request for that provider. Cloudflare's AI Gateway, for example, [has a token of its own](https://developers.cloudflare.com/ai-gateway/configuration/authentication/). In its address, `app` and `main` stand here for your account and your gateway:

```toml wye.toml
[[upstreams]]
provider = "anthropic"
base_url = "https://gateway.ai.cloudflare.com/v1/app/main/anthropic"
provider_key = { env = "ANTHROPIC_API_KEY" }
headers = { cf-aig-authorization = { env = "CF_AIG_AUTHORIZATION" } }
```

The variable holds the whole value, which is the word `Bearer`, a space and the token. I know this gateway only from its documentation and haven't tried it with Wye yet.

A value that isn't secret can stand in the config itself, as in `headers = { x-team = "search" }`. A secret can also come from a file or [a command](#a-key-from-a-command), as a key does. If a caller sends a header of the same name, the one in the config replaces it. Some headers differ from request to request, such as `host` and `anthropic-beta`, so Wye doesn't let a config set them. Wye 0.2 has no `headers`.

## Claude on AWS

AWS has Claude in two services, [Bedrock](https://docs.aws.amazon.com/bedrock/latest/userguide/inference-messages-api.html), which Amazon runs, and [Claude Platform on AWS](https://platform.claude.com/docs/en/build-with-claude/claude-platform-on-aws), which Anthropic runs. Both take an API key from the AWS Console, or a short-term one that [a command](#a-key-from-a-command) makes. If Wye itself runs at AWS, leave `provider_key` out, and Wye makes its keys from the role of its machine:

```toml wye.toml
[[upstreams]]
provider = "bedrock"
base_url = "https://bedrock-runtime.us-west-2.amazonaws.com/anthropic"
model_prefix = "us.anthropic."
```

I've tried this only with mock servers so far. For the same credentials, Wye's signature is the one that AWS's own packages make. The role can be that of an EC2 instance, of a task on ECS or Fargate, or of a pod on EKS, by Pod Identity or IRSA. Such a key expires after 12 hours at most, and Wye makes the next one after three minutes. No command runs for this, so the container image can do it too.

Besides [the permissions for the models](https://docs.aws.amazon.com/bedrock/latest/userguide/inference-prereq.html), the role needs [`bedrock:CallWithBearerToken`](https://docs.aws.amazon.com/bedrock/latest/userguide/api-keys-permissions.html). For an address with `bedrock-mantle`, it needs `bedrock-mantle:CreateInference` and `bedrock-mantle:CallWithBearerToken` instead. If Wye runs in a container on an EC2 instance, set the instance's [hop limit](https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/instancedata-data-retrieval.md#imds-considerations) to 2, or the role's credentials don't reach the container.

## Claude on Google Cloud

Vertex AI, which Google now calls Agent Platform, has Claude at an address with your project and a location in it, here `app` and `global`. I've tried it only with a mock server so far, which got the same requests from Wye as from Anthropic's own client for Vertex AI.

```toml wye.toml
[[upstreams]]
provider = "vertex"
base_url = "https://aiplatform.googleapis.com/v1/projects/app/locations/global"
provider_key = { command = "gcloud auth print-access-token" }
```

This command prints an access token for the account you use with `gcloud`, so run `gcloud auth login` first if you never have. Such a token expires after an hour, and `gcloud` prints the same one again until a few minutes before that. So Wye runs the command every three minutes, unless `every` says otherwise.

If Wye itself runs in Google Cloud, leave `provider_key` out. Virtual machines, GKE and Cloud Run have a [metadata server](https://docs.cloud.google.com/compute/docs/access/authenticate-workloads), which gives a program the token of the service account it runs as, and Wye asks there. That account needs the role `roles/aiplatform.user`. No command runs for this, so the container image can do it too.

To keep requests in the US, use `https://aiplatform.us.rep.googleapis.com/v1/projects/app/locations/us`, and for the EU the same with `eu` in both places. Either [costs 10% more](https://platform.claude.com/docs/en/about-claude/pricing#cloud-platform-pricing) than `global`.

Agents and SDKs talk to Wye as if it were Anthropic. In Claude Code, [turn off its own setting](coding-agents.md#claude-code) for Google Cloud if you've used that so far. Wye puts the model into the address, where Vertex AI wants it, and writes `claude-haiku-4-5-20251001` as `claude-haiku-4-5@20251001` there. Some things are different from Anthropic's own API:

- Vertex AI has messages and token counting. Requests for files, batches and the list of models go to another provider with Anthropic's API, or get a 404 if there is none.
- It [doesn't have every feature](https://platform.claude.com/docs/en/build-with-claude/claude-models-on-google-cloud/google-managed#feature-support). Web fetch and code execution are missing, for example. A beta feature that it doesn't know gets a 400, and Claude Code 2.1.314 or later then [asks again without it](https://code.claude.com/docs/en/llm-gateway-protocol#automatic-retry-and-error-forwarding). So the log can show a few of these errors at the start of a session.
- Opus 5.6 answers 403 until you [turn on data sharing](https://platform.claude.com/docs/en/build-with-claude/claude-models-on-google-cloud/google-managed#data-sharing).
- Google sets the prices, so the log has no costs until you [enter them](usage.md#prices).

Google Cloud also has [a service that Anthropic runs](https://platform.claude.com/docs/en/build-with-claude/claude-models-on-google-cloud/anthropic-managed), with Anthropic's own API. For that service, take `provider = "anthropic"`, the address `https://claude.googleapis.com/v1/projects/app/locations/global/workspaces/<workspace>/invoke`, and the command `gcloud auth application-default print-access-token`. In Google Cloud, it needs no `provider_key` either, and the role is `roles/claude.user`.

## Behind a company proxy

If `HTTPS_PROXY` names a proxy, the gateway uses it for every connection to another machine, except to the hosts in `NO_PROXY`. curl and many agents read the same variables, so in a company your shell may have them already. Wye 0.2 ignores them.

```bash
export HTTPS_PROXY=http://proxy.example.com:3128
export NO_PROXY=.example.com,10.0.0.0/8
wye check
wye start
```

`wye check` tries the way through the proxy. `wye start` gives both variables to the gateway in the background, which keeps them until you run `wye start` again. In a container, `-e HTTPS_PROXY -e NO_PROXY` passes them on.

The proxy learns which provider Wye talks to, but it can't read the requests. Some proxies do open encrypted traffic, and encrypt it again with a certificate of the company. Name that certificate in [`ca_file`](config.md) for each provider. If your shell has `NODE_EXTRA_CA_CERTS`, that's the file.

The address can hold a name and a password, as in `http://alice:secret@proxy.example.com:3128`. Wye can't use a SOCKS proxy, or one that asks for a Windows sign-in (NTLM or Kerberos). For the second kind there is [Px](https://github.com/genotrance/px), which runs on your machine and signs in for you, so `HTTPS_PROXY` names Px instead.

I tried this with [mitmproxy](https://mitmproxy.org), but I don't work behind a company proxy myself. If yours gives you trouble, please [tell me](https://github.com/askrid/wye/issues).

## The providers

- `anthropic` is Anthropic, or with a `base_url` any service that has its API. Wye sends the key as `x-api-key`, and a short-lived access token as `Authorization: Bearer`. If your key isn't tied to a workspace, set `workspace_id`, which Wye 0.2 doesn't have here. In 0.2, an entry without `provider` is this one.
- `openai` is OpenAI, or with a `base_url` any service that has its Responses or Chat Completions API. Wye sends the key as `Authorization: Bearer`.
- `claude-platform-aws` is Claude Platform on AWS, where Anthropic runs [Claude on AWS](#claude-on-aws). It needs the address with your region and a workspace id.
- `bedrock` is Amazon's [Claude on AWS](#claude-on-aws), at one of two addresses. AWS [recommends](https://docs.aws.amazon.com/bedrock/latest/userguide/endpoints.html) `https://bedrock-runtime.<region>.amazonaws.com/anthropic`. A model's name says there where it may run, so set `model_prefix = "us.anthropic."` for the US, or `"global.anthropic."` for anywhere. `https://bedrock-mantle.<region>.api.aws/anthropic` needs no `model_prefix`, but [doesn't have](https://docs.aws.amazon.com/bedrock/latest/userguide/models-endpoint-availability.html) Opus 5.6, Sonnet 5.6 and Fable 5.2. Wye 0.2 can use only this address. [Neither has](https://docs.aws.amazon.com/bedrock/latest/userguide/model-card-anthropic-claude-opus-5-5.html) web search, web fetch or code execution.
- `vertex` is Vertex AI, where Google runs [Claude on Google Cloud](#claude-on-google-cloud). It takes an access token of Google's.

I haven't yet run Claude Platform on AWS, Bedrock or Vertex AI against the real services. Azure, and the service that Anthropic runs on Google Cloud, I know only from their documentation. With Ollama, I've had answers from a small model in Claude Code, Codex, Goose and Aider. At OpenRouter, Groq, Google's Gemini API and ten more I've only run `wye check`, which found the address right.

A provider that gets your own login can't share a model with another. If `wye init` set you up that way, a second provider for the same models means giving Wye an API key for the first as well. When Wye runs as a service, put the keys in files, as in `provider_key = { file = "anthropic.key" }`, or in your keychain, since a service doesn't get the keys in your shell's variables.
