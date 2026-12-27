#!/bin/sh
# Find a Ruby that has Prism, then run leads.rb. The project's own Ruby may not be installed,
# and the code is only parsed, so any version with Prism is good enough.
has_prism() { "$1" -rprism -e '' >/dev/null 2>&1; }

ruby=${RUBY_IR_RUBY:-ruby}
if ! has_prism "$ruby"; then
  for ruby in $(find ~/.rbenv/versions ~/.rubies ~/.asdf/installs/ruby ~/.local/share/mise/installs/ruby \
    /opt/rubies /opt/homebrew/opt/ruby /usr/local/opt/ruby -maxdepth 3 -path '*/bin/ruby' 2>/dev/null | sort -r); do
    has_prism "$ruby" && break
  done
fi
has_prism "$ruby" || { echo "No Ruby with Prism found. Set RUBY_IR_RUBY to its path." >&2; exit 1; }
RUBY_IR_RUBY=$ruby exec "$ruby" "$(dirname "$0")/leads.rb" "$@"
