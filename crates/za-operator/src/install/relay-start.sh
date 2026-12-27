set -eu
umask 077
cd "$HOME/ZeroAgent-Relay"
case "$HOME" in *[!a-zA-Z0-9_./-]*) exit 2;; esac
unit=zeroagent-relay.service
if [ "$(id -u)" = 0 ]; then
  manager=--system
  folder=/etc/systemd/system
else
  manager=--user
  folder="$HOME/.config/systemd/user"
  mkdir -p "$folder"
  test "$(loginctl show-user "$(id -u)" -p Linger --value)" = yes || loginctl enable-linger "$(id -un)"
fi
test "$(systemctl "$manager" show "$unit" -p LoadState --value)" = not-found
test -z "$(systemctl "$manager" show "$unit" -p DropInPaths --value)"
set -C
cat > "$folder/$unit" <<EOF
[Unit]
Description=ZeroAgent browser Relay
After=network.target
[Service]
WorkingDirectory=$HOME/ZeroAgent-Relay
ExecStart=$HOME/ZeroAgent-Relay/bfg relay serve-ui --config $HOME/ZeroAgent-Relay/relay.json
Restart=on-failure
RestartSec=5
NoNewPrivileges=yes
PrivateTmp=yes
[Install]
WantedBy=default.target
EOF
systemctl "$manager" daemon-reload
systemctl "$manager" enable --now "$unit"
sleep 1
systemctl "$manager" is-active --quiet "$unit"
