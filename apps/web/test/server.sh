#!/usr/bin/env bash
# In the container: pytty without a window, with a false agent, and with other machines when
# tyttyy is there.
export HOME=/root SHELL=/bin/bash LANG=C.UTF-8 PYTTY_LOG=${PYTTY_LOG:-warn}
apt-get update -qq >/dev/null && apt-get install -y -qq fontconfig >/dev/null 2>&1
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
[sidebar]
show = "always"
TOML
if command -v tyttyy >/dev/null; then
  cat >> ~/.config/pytty/config.toml <<'TOML'
[[hosts]]
name = "main"
transport = ["sh", "-c", "mkdir -p /tmp/main && TYTTYY_STATE_DIR=/tmp/main exec tyttyy serve"]
[[hosts]]
name = "away"
transport = ["false"]
TOML
fi
# An agent with a conversation in a file, as Claude Code writes it.
cat > ~/bin/claude <<'AGENT'
#!/bin/bash
folder=~/.claude; id=ab-$$
mkdir -p $folder/sessions $folder/projects/-work
echo "{\"sessionId\":\"$id\"}" > $folder/sessions/$$.json
log=$folder/projects/-work/$id.jsonl
say() { printf '{"type":"%s","message":{"role":"%s","content":[{"type":"text","text":"%s"}]}}\n' "$1" "$1" "$2" >> "$log"; }
printf '\e]0;Tomatoes\a'
say user "How often must I water the tomatoes?"
say assistant "Each morning, **2 litres** for each plant:\\n\\n1. Check the soil\\n2. Water the roots, not the leaves\\n\\n\`\`\`sh\\nwater --plant tomato --litres 2\\n\`\`\`"
echo "* Each morning, 2 litres for each plant."
while IFS= read -r -p "> " line; do
  say user "$line"; sleep 0.3; say assistant "You said: $line"; echo "* You said: $line"
done
AGENT
chmod +x ~/bin/claude
cd ~/work/garden
exec /pytty/bin/pytty-headless --anyone
