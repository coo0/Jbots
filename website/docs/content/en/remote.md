# Working across devices

Open a project on a server, control an existing session from your phone, or send a long task to a machine that can stay online.

## Open a remote workspace

Use a [remote workspace](https://playbook.openbitfun.com/capabilities/feature.remote-workspaces/) when the project lives on an SSH host, in a Docker container, or in a WSL distribution on a Windows machine.

1. Click **+** in the sidebar and choose SSH, Docker, or WSL.
2. Select the target. For SSH, choose a saved connection or import a host from `~/.ssh/config` and test the connection.
3. Open the project folder on the target. In the workspace terminal, run `pwd` to check the working directory.

File operations and terminal commands run in that environment. If a build tool is missing, check its installation on the target.

## Continue a session from a phone or browser

Keep the computer running Desktop or the CLI daemon awake and connected. On Desktop, sign in under **Settings → Account → Profile** and check that the computer allows remote control. On the 2.0 phone app or [browser controller](https://super.openbitfun.com/), sign in to the same account using the same method. Choose the computer and open its session.

The computer continues to run the task. You can review progress and answer approval requests from your phone. Sharing the entire screen requires separately enabling [Remote Desktop](https://playbook.openbitfun.com/capabilities/feature.remote-connect/) on the host.

## Switch between computers

With several computers online, expand a device in the sidebar to see its workspaces and sessions. Check the device name before opening a terminal. For example, selecting your Linux server lets you inspect its build logs while your laptop displays the session. See [Fleet](https://playbook.openbitfun.com/capabilities/feature.fleet/) for tasks that span devices.

## Send a long task to another host

Use [Detached Dispatch](https://playbook.openbitfun.com/capabilities/feature.detached-dispatch/) to run a job in a separate Git worktree. For an SSH target, install a compatible CLI there, save the SSH connection, and select the host from **This computer** below the input box. For an online device on your account, ask the agent to dispatch the task to that device by name.

Wait for the target to confirm acceptance before disconnecting. Keep the target running. Reopen the session to check progress, answer pending requests, and review changes before syncing them back.
