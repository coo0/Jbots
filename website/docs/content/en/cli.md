# OpenBitFun CLI

Install the command-line tool, start an interactive session, and run a single task that returns JSON for a script.

## Install a release

Download the `OpenBitFun-CLI` archive for your operating system and processor from [GitHub Releases](https://github.com/openBitFun/OpenBitFun/releases). Extract the entire archive. Keep the `resources` directory beside `openbitfun` or `openbitfun.exe`.

Add the directory containing the executable to your `PATH`, open a new terminal, and check the installation.

```sh
openbitfun --help
openbitfun doctor
```

If the shell cannot find the command, check that `PATH` points to the directory containing the executable. The [CLI guide](https://github.com/openBitFun/OpenBitFun/blob/main/src/apps/cli/README.md) also covers installation from source.

## Work in the terminal

Run `openbitfun` from the project directory. In the interactive interface, enter `/connect` to add a model if needed, then `/models` to select one. Ask the agent to explain a file. Review permission requests as they appear.

Use `/diff` to inspect changes and `/sessions` to return to a saved conversation.

## Run one task from a script

Try a self-contained prompt from your shell after configuring a model.

```sh
openbitfun exec "Suggest a short title for a guide to running tests on Linux." --output-format json
```

Check the exit code before using the result. In JSON mode, standard output contains one result object. Diagnostics go to standard error. By default, `exec` rejects tool requests that need approval. Use the interactive interface for tasks where you want to review each request.

## Open the browser interface

Run `openbitfun web` and open the address printed in the terminal. If the server runs in the foreground, keep that terminal open. For more commands, see the [CLI and TUI handbook](https://playbook.openbitfun.com/capabilities/feature.cli-tui/).
