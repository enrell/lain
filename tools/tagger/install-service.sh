#!/usr/bin/env bash
set -euo pipefail

TAGGER_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DATA_DIR="${LAIN_HOME:-$HOME/.local/share/lain}"
UNIT_DIR="$HOME/.config/systemd/user"
UNIT_PATH="$UNIT_DIR/lain-tagger.service"

mkdir -p "$UNIT_DIR" "$DATA_DIR"

cat >"$UNIT_PATH" <<EOF
[Unit]
Description=Lain local visual tagger (JoyTag)
After=network.target

[Service]
WorkingDirectory=$TAGGER_DIR
ExecStart=$TAGGER_DIR/.venv/bin/python $TAGGER_DIR/server.py --host 127.0.0.1 --port 9378 --unix-socket $DATA_DIR/tagger.sock --idle-unload 120
Environment=PYTHONUNBUFFERED=1
Restart=on-failure
RestartSec=2

[Install]
WantedBy=default.target
EOF

systemctl --user daemon-reload
systemctl --user enable lain-tagger.service
systemctl --user restart lain-tagger.service
systemctl --user status lain-tagger.service --no-pager
