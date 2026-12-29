# A command of the user moves the programs of a tab to another machine

Status: accepted. Extends ADR 0037. ADR 0044 lets another member of the cluster run the command.

A process cannot move to another machine, but the conversation of an agent can continue there, when
its files are on the other machine. pytty does not know the agents and their files, and it does not
copy files between machines. So a command of the user (`[[hosts]] move_command`) does that part, and
pytty moves the tab.

## Decision

- The command runs on this computer. It gets the panes as JSON on stdin, ends their programs, and
  answers with the command that continues each one ([config.md](../config.md#the-move-command)). pytty
  then opens the same splits on the other machine and closes the tab.
- The tab stays until the command answers, also when its programs end in the meantime. After a
  failure, the command can name commands that continue the programs here.
- A tab with only shells needs no command: new shells start in the same directories.
- A tab dropped on a machine goes to the space with the name of its space, and pytty makes one when
  there is none. The names of the spaces are the priorities of the user, on each machine the same. A
  space with no name has the name of a directory, which says nothing about the other machine, so its
  tabs go to the space that showed last there.
- The window keeps the space on screen: the user moves a tab away to continue with the others.

## Considered Options

- Freeze and copy the process (CRIU). Rejected: its connections, its terminal and the files that it has
  open are on the first machine.
- Support for each agent in pytty. Rejected: the places of the conversations change with the versions
  of the agents, and the way that files come to the other machine is different for each user.
- Show the spaces of a machine while a drag waits on its row. Rejected: libadwaita takes the page out
  of its tab view during the drag, and a change of the space on screen changes the tab views. The menu
  of the tab names a space of another machine instead.

## Consequences

- What runs at the moment ends: a turn of an agent, and the programs that it started.
- The scrollback does not move. An agent draws its conversation again.
