# Desktop quickstart

Install OpenBitFun, connect a model, and ask your first question about a project you know.

## Install the desktop app

Choose the package for your operating system and processor on the [download page](https://openbitfun.com/download). Desktop runs on macOS, Windows, and Linux. For packages with a matching `.sig` file, follow the [download verification guide](https://github.com/openBitFun/OpenBitFun/blob/main/docs/verify-downloads.md) before installing.

## Connect a model

1. Open **Settings → Device → Models** and add your provider.
2. Enter the credentials your provider requires in the connection form. Keep API keys out of chat messages.
3. Pick a model, click **Test**, and set it as **Primary** once the test succeeds.

For a custom gateway, enter its base URL and select the API format it supports. If you get a 404, compare the URL preview with the endpoint in the gateway documentation. For example, a gateway that accepts `/v1/chat/completions` may reject requests to `/v1/responses`. See [Models and providers](https://playbook.openbitfun.com/capabilities/setting.ai.models/) for other formats.

## Start a session

Click **+** in the sidebar and open a project folder. Choose **New session** beside the project, select **Standard**, and check the model below the input box.

The default **Full access** mode lets the agent edit files and run commands without routine prompts. To review approval requests yourself, select **Ask** below the input box. Ordinary workspace edits can still proceed. See [Permissions and auto-approval](/reference/setting.ai.permissions/) for details.

Try this prompt in a project with tests.

> Find the command for running one test in this project. Show me the file that defines it and explain how to choose the test. Leave the files unchanged.

## Check the answer

Open the file the agent cites and compare the command with the project’s own instructions. Review any permission requests before approving them. If you want the agent to run the test, name the test in a follow-up and check the output. Use the [diff view](https://playbook.openbitfun.com/capabilities/feature.files-editor/) to inspect any edits.
