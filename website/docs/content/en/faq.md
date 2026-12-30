# Frequently asked questions

Check supported platforms and models, what the MIT license covers, when you need an account, where session data lives, and how to reconnect after an upgrade.

## What is OpenBitFun?

OpenBitFun is an open-source AI agent workspace for software development. An agent can read and edit project files, run terminal commands and tests, and show you the changes for review. You can work in the desktop app or the command line, then follow the same session from a phone or browser.

## Which platforms does OpenBitFun support?

The desktop app and CLI run on macOS (Apple silicon and Intel), Windows (x64), and Linux (x64 and ARM64). Phone apps for Android, iOS, and HarmonyOS control a computer that runs Desktop or the CLI daemon. Check [GitHub Releases](https://github.com/openBitFun/OpenBitFun/releases) for the packages published with each version. The [mobile guide](https://github.com/openBitFun/OpenBitFun/blob/main/src/apps/mobile-nsh/README.md) explains how to build the phone apps from source.

## Which AI models can I use?

Add a built-in provider or a custom endpoint with your own credentials. Custom endpoints can use the OpenAI chat completions, OpenAI responses, Anthropic messages, or Gemini generateContent format. You can assign different models as Primary, Fast, and Economy defaults. See [Models and providers](https://docs.openbitfun.com/reference/setting.ai.models/) for the setup steps.

## Can I use OpenBitFun with Claude Code, Codex, or Cursor?

Yes. OpenBitFun finds existing work from Claude Code, Codex, OpenCode, Cursor, DeepSeek Harness, Pi, and Zcode. Discovered Skills are available to use, and past sessions continue on independent branches. You can import MCP servers and Hooks after reviewing conflicts. See [the compatibility reference](https://docs.openbitfun.com/reference/feature.ecosystem-compatibility/).

## Is OpenBitFun open source? What costs extra?

The core code is available under the [MIT License](https://github.com/openBitFun/OpenBitFun/blob/main/LICENSE). Bundled components have their own [license notices](https://github.com/openBitFun/OpenBitFun/blob/main/THIRD_PARTY_NOTICES.md). Model providers and hosted services set their own terms. Check your provider’s pricing and quota before running a large task.

## Do I need an account or a server?

You can work locally or open an SSH or Docker workspace without an OpenBitFun account. You still need access to the model and workspace you choose. To control your computer through the official phone app or [browser](https://super.openbitfun.com/), sign in on both devices. The official service handles the connection without requiring you to deploy a server.

## Where do my files and conversations live?

The host that owns a session stores its history. Project files live in the selected workspace. Remote clients read this data on demand, so keeping a separate backup is important.

Device-control messages use end-to-end encryption. Hosted services process account, device, and routing information. Model requests, messaging bots, and published Pages have separate data flows. See the [connection and privacy FAQ](https://github.com/openBitFun/OpenBitFun/blob/main/src/apps/relay-server/FAQ.md) for details.

## What carries over from 1.x?

Version 2.0 can read saved sessions, workspaces, and settings from 1.x. Remote control requires 2.0 on both ends. [Update both devices](https://openbitfun.com/download) and sign in again using the same account. Legacy relay invitations no longer pair devices.

## Why is my computer missing from the device list?

Check that the host is awake, connected, running Desktop or the CLI daemon, and allowing remote control. Then check how you signed in. GitHub and email verification create separate accounts even when the email addresses match. Use the same sign-in method on both devices and reopen the [device list](https://playbook.openbitfun.com/capabilities/feature.remote-connect/).
