#!/usr/bin/env bash
# In the container: pytty without a window, with a false agent, and with other machines when
# tyttyy is there.
export HOME=/root SHELL=/bin/bash LANG=C.UTF-8 PYTTY_LOG=${PYTTY_LOG:-warn}
[[ ${PYTTY_TEST:-} != read ]] || PYTTY_TEST_EXTRA="python3 ${PYTTY_TEST_EXTRA:-}"
apt-get update -qq >/dev/null && apt-get install -y -qq fontconfig ${PYTTY_TEST_EXTRA:-} >/dev/null 2>&1
mkdir -p ~/.config/pytty ~/bin ~/work/garden ~/work/kitchen /run/user/0
export XDG_RUNTIME_DIR=/run/user/0 PATH=$HOME/bin:$PATH
cat > ~/.bashrc <<'RC'
PS1='\[\e[32m\]\w\[\e[0m\] $ '
RC
cat > ~/.config/pytty/config.toml <<'TOML'
[web]
enabled = true
port = 9090
link_ports = "9001-9002"
agent = "claude"
dictation = "sleep 1; sed s/comic/commit/"
speech = "tee /tmp/speech > /dev/null; echo laita se comic"
[theme]
appearance = "system"
[sidebar]
show = "always"
TOML
[[ -z "${PYTTY_TEST_CLUSTER:-}" ]] || printf '[cluster]\nenabled = true\n' >> ~/.config/pytty/config.toml
if command -v tyttyy >/dev/null; then
  cat >> ~/.config/pytty/config.toml <<'TOML'
[[hosts]]
name = "main"
transport = ["sh", "-c", "mkdir -p /tmp/main && TYTTYY_STATE_DIR=/tmp/main exec env XDG_STATE_HOME=/tmp/main tyttyy serve"]
[[hosts]]
name = "away"
transport = ["false"]
TOML
fi
# A false agent: each answer is longer than the screen of a phone.
cat > ~/bin/claude <<'AGENT'
#!/bin/bash
printf '\e]0;Tomatoes\a'
while IFS= read -r -p "❯ " line; do
  # Claude Code can use the whole screen too.
  [[ $line != "whole screen" ]] || printf '\e[?1049h'
  printf '\n● You said: %s\n\n' "$line"
  for i in $(seq 1 60); do echo "  $i. Water the roots of each plant in the morning, not its leaves."; done
  echo
done
AGENT
chmod +x ~/bin/claude
if [[ ${PYTTY_TEST:-} == read ]]; then
  for name in claude codex agy; do install -m 755 /test/agents.py ~/bin/$name; done
fi
cd ~/work/garden
exec /pytty/bin/pytty-headless --anyone
