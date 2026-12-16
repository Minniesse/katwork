#!/bin/sh
# Checks docker/craft-binaries.lock, the Craft forks' pinned commits and build features (plan Task 13, R28).
#
#   scripts/check-craft-lock.sh [lock]                  check the lock (default docker/craft-binaries.lock)
#   scripts/check-craft-lock.sh --allow-missing [lock]  the same, but list the apps without a row instead of failing
#   scripts/check-craft-lock.sh --check-profiles [lock]  also check feature lists against pinned fork profiles
#   scripts/check-craft-lock.sh --check-profiles-dir <dir> [lock]  the same, reading <dir>/<app>.tsv, no network
#   scripts/check-craft-lock.sh --self-test             run the check on built-in bad and good rows
#
# A row is nine whitespace-separated columns:
#   app repo commit cli_package cli_bin features web_dir web_features thai_gate
# Rows use LF, canonical build inputs and comma-separated Cargo feature tokens.
# Each fork has exactly one row and a pinned commit. The check rejects KatWork gates and
# defaults in either feature column, including through dependencies. Build profiles also
# constrain otherwise valid feature names to the lists the pinned forks test.
# --allow-missing reports absent app rows during a staged lock update and refuses a complete lock.
set -u

APPS="wordcraft gridcraft pdfcraft deckcraft designcraft vectorcraft figcraft photocraft lightcraft cadcraft filmcraft effectcraft soundcraft katwork-bridge"
# The features each fork's KatWork build must leave off: the plan's six gates (plugin-hosts to model-download),
# the fork gates and FilmCraft features that enable network model downloads.
GATES="plugin-hosts js collab plugins network model-download font-download self-update scripting heic ssip heif rawnind-model whisper speech-download neural-voices download"
# Task 14 excludes both the app gate and the shared crates' codec features.
GATES="$GATES patent-codecs h264 h264enc h264-decode h264-encode hevc hevcenc hevc-decode hevc-encode
  aac aac-decode aac-encode ac3 ac3-decode ac3-encode eac3 eac3-encode
  prores dnx dnxhd dnxhr apv apv-decode apv-encode mpeg2 mpeg2v mpeg2-decode mpeg2-encode
  craft-audio/decode craft-audio/decode-native craft-audio/encode craft-audio/symphonia craft-audio/rayon
  craft-heif/decode"
# Apps whose Thai gate test must be pinned (Tasks 18-22 each add theirs).
REQUIRE_THAI_GATE=""
# The Task 13 forks with a checked scripts/katwork-profile.tsv. The others use no explicit features.
PROFILE_APPS="wordcraft pdfcraft deckcraft filmcraft vectorcraft figcraft photocraft lightcraft effectcraft soundcraft"

check() {
  # awk reads an operand like name=value as an assignment: qualify a relative lock path.
  case "$1" in /*|./*|../*) lockfile=$1 ;; *) lockfile=./$1 ;; esac
  # The paths go through the environment: awk -v would decode a backslash escape in them.
  CRAFT_LOCK="$1" CRAFT_PROFILES="${3:-}" LC_ALL=C awk -v apps="$APPS" -v gates="$GATES" -v thai="$REQUIRE_THAI_GATE" \
    -v allow_missing="${2:-}" -v profile_apps="$PROFILE_APPS" '
    BEGIN {
      lock = ENVIRON["CRAFT_LOCK"]; profiles = ENVIRON["CRAFT_PROFILES"]
      n = split(apps, a, " "); for (i = 1; i <= n; i++) known[a[i]] = 1
      n = split(gates, g, " "); for (i = 1; i <= n; i++) gate[g[i]] = 1
      n = split(thai, t, " "); for (i = 1; i <= n; i++) needthai[t[i]] = 1
      n = split(profile_apps, p, " "); for (i = 1; i <= n; i++) profiled[p[i]] = 1
      bad = 0
    }
    function fail(msg) { printf "%s:%d: %s\n", FILENAME, FNR, msg; bad = 1 }
    function check_features(list, col,   k, m, it, item, last) {
      if (list == "-") return
      m = split(list, it, ",")
      for (k = 1; k <= m; k++) {
        if (it[k] == "") { fail(col " has an empty item"); continue }
        if (it[k] !~ /^([a-z0-9_-]+[?]?\/|dep:)?[a-z0-9_-]+$/) {
          fail(col " has a noncanonical feature token"); continue
        }
        item = it[k]; sub(/[?]\//, "/", item)
        last = item; sub(/^(dep:|.*\/)/, "", last)
        if (last == "default") fail(col " names " it[k] ", which turns gates back on")
        else if (item in gate) fail(col " names the KatWork gate " it[k])
        else if (last in gate) fail(col " turns the KatWork gate " last " on through " it[k])
      }
    }
    function profile_matches(file, package, target, features,   status, line, fields, matched) {
      while ((status = (getline line < file)) > 0) {
        if (line ~ /^[ \t]*(#|$)/) continue
        if (split(line, fields) == 5 && fields[1] == package && fields[2] == target) {
          if ((fields[3] "") != (features "")) { close(file); return 0 }
          matched = 1
        }
      }
      close(file)
      # A read error can follow a matching row, so require EOF.
      return status == 0 && matched
    }
    /\r/ { fail("CR in line"); next }
    /^[ \t]*(#|$)/ { next }
    {
      if (NF != 9) { fail("expected 9 columns, found " NF); next }
      app = $1
      if (!(app in known)) fail("unknown app " app)
      if ($2 != "https://github.com/Minniesse/" app) fail("repo must be https://github.com/Minniesse/" app)
      if ($3 !~ /^[0-9a-f]+$/ || length($3) != 40) fail("commit must be 40 lower-case hex characters")
      if (app in seen) fail("duplicate row for " app)
      seen[app] = 1
      if (app == "katwork-bridge") {
        if ($4 != "-" || $5 != "-" || $6 != "-" || $7 != "-" || $8 != "-" || $9 != "-")
          fail("the bridge must use - for its build inputs")
      } else {
        if ($4 != app "-cli") fail("cli_package must be " app "-cli")
        if ($5 != app "-cli") fail("cli_bin must be " app "-cli")
        if ($7 != "apps/" app "-web") fail("web_dir must be apps/" app "-web")
        if ($9 != "-" && $9 !~ /^[a-z0-9_-]+::[A-Za-z0-9_]+$/) fail("invalid thai_gate")
        if ((app in needthai) && $9 == "-") fail(app " needs its thai_gate")
        check_features($6, "features"); check_features($8, "web_features")
        if (profiles != "") {
          if (app in profiled) {
            file = profiles "/" app ".tsv"
            if (!profile_matches(file, $4, "native", $6)) fail(app " features differ from its pinned CLI profile")
            if (!profile_matches(file, substr($7, 6), "wasm32", $8)) fail(app " web_features differ from its pinned web profile")
          } else if ($6 != "-" || $8 != "-") fail(app " has explicit features without a pinned profile")
        }
      }
      rows++
    }
    END {
      missing = ""
      for (i = 1; i <= n_apps(); i++) if (a[i] != "katwork-bridge" && !(a[i] in seen)) missing = missing " " a[i]
      if (missing != "") {
        if (allow_missing == "--allow-missing") printf "check-craft-lock: no row yet for:%s\n", missing
        else { printf "%s: no row for:%s\n", lock, missing; bad = 1 }
      } else if (allow_missing == "--allow-missing") {
        printf "%s: every app has a row: drop --allow-missing\n", lock; bad = 1
      }
      if (!bad) printf "check-craft-lock: ok (%d rows)\n", rows; exit bad
    }
    function n_apps(   c, k) { c = 0; for (k in a) c++; return c }
  ' "$lockfile"
}

check_profiles() {
  dir=$(mktemp -d "${TMPDIR:-/tmp}/craft-lock.XXXXXX") || return 1
  trap 'rm -rf "$dir"' EXIT
  check "$1" > "$dir/preflight" || { cat "$dir/preflight"; return 1; }
  while read -r app _repo commit _rest || [ -n "$app" ]; do
    case " $PROFILE_APPS " in
      *" $app "*)
        curl --fail --silent --show-error --retry 2 --max-time 20 --proto '=https' \
          --output "$dir/$app.tsv" "https://raw.githubusercontent.com/Minniesse/$app/$commit/scripts/katwork-profile.tsv" ||
          return 1 ;;
    esac
  done < "$1"
  check "$1" "" "$dir"
}

# check_profiles_dir <dir> [lock]: like check_profiles, with each profile read from <dir>/<app>.tsv.
check_profiles_dir() {
  check "$2" > /dev/null || { check "$2"; return 1; }
  check "$2" "" "$1"
}

self_test() {
  dir=$(mktemp -d "${TMPDIR:-/tmp}/craft-lock.XXXXXX") || exit 1
  trap 'rm -rf "$dir"' EXIT
  c=0123456789abcdef0123456789abcdef01234567
  ok="soundcraft https://github.com/Minniesse/soundcraft $c soundcraft-cli soundcraft-cli - apps/soundcraft-web - -"
  failed=0
  # A good row for every required app the case's own rows do not name, so each case tests only its row.
  fill() {
    for a in $APPS; do
      [ "$a" = katwork-bridge ] && continue
      printf '%s\n' "$1" | awk -v a="$a" '$1 == a { f = 1 } END { exit !f }' && continue
      echo "$a https://github.com/Minniesse/$a $c $a-cli $a-cli - apps/$a-web - -"
    done
  }
  # case_ <want 0|1> <name> <rows>; FILL=0 leaves the other apps out, MODE=--allow-missing runs that mode.
  case_() {
    { echo '# lock'; [ "${FILL:-1}" = 1 ] && fill "$3"; printf '%s\n' "$3"; } > "$dir/lock"
    if [ "${MODE:-}" = --check-profiles ]; then
      PATH="$dir/bin:$PATH" FIXTURE_PROFILES="$dir/downloads" \
        sh "$0" --check-profiles "$dir/lock" > "$dir/out" 2>&1; got=$?
    elif [ "${MODE:-}" = --check-profiles-dir ]; then
      sh "$0" --check-profiles-dir "${PROFILE_FLAT:?}" "$dir/lock" > "$dir/out" 2>&1; got=$?
    else
      REQUIRE_THAI_GATE=${THAI:-} check "$dir/lock" "${MODE:-}" "${PROFILE_DIR:-}" > "$dir/out" 2>&1; got=$?
    fi
    if [ "$got" != "$1" ]; then
      echo "self-test FAIL: $2 (want $1, got $got)"; sed 's/^/  /' "$dir/out"; failed=1
    fi
  }
  web_feat() { echo "$ok" | sed "s|apps/soundcraft-web - -|apps/soundcraft-web $1 -|"; }
  feat() { echo "$ok" | sed "s| soundcraft-cli - | soundcraft-cli $1 |"; }
  case_ 0 "a good row" "$ok"
  case_ 0 "a good row with a trailing tab-separated layout" "$(printf '%s' "$ok" | tr ' ' '\t')"
  case_ 0 "a feature that only starts like a gate" "$(feat networking)"
  case_ 0 "a dependency feature that only ends like a gate" "$(feat soundcraft-engine/networking)"
  case_ 0 "pdfcraft keeps mcp" "pdfcraft https://github.com/Minniesse/pdfcraft $c pdfcraft-cli pdfcraft-cli mcp apps/pdfcraft-web - -"
  case_ 0 "the bridge row" "katwork-bridge https://github.com/Minniesse/katwork-bridge $c - - - - - -"
  case_ 1 "eight columns" "$(echo "$ok" | sed 's/ -$//')"
  case_ 1 "ten columns" "$ok extra"
  case_ 1 "a 39-character commit" "$(echo "$ok" | sed "s/$c/$(echo $c | cut -c1-39)/")"
  case_ 1 "a 41-character commit" "$(echo "$ok" | sed "s/$c/${c}0/")"
  case_ 1 "an upper-case commit" "$(echo "$ok" | sed "s/$c/$(echo $c | tr a-f A-F)/")"
  case_ 1 "web_features naming plugins" "$(echo "$ok" | sed 's|apps/soundcraft-web - -|apps/soundcraft-web plugins -|')"
  case_ 1 "a gate among several features" "$(feat denoise,network)"
  # The plan's six gates, named here so that dropping one from GATES fails the self-test.
  for g in plugin-hosts js collab plugins network model-download; do
    case "$GATES " in *" $g "*|"$g "*) ;; *) echo "self-test FAIL: GATES lacks the plan's gate $g"; failed=1 ;; esac
  done
  case_ 1 "features naming plugin-hosts" "$(feat plugin-hosts)"
  case_ 1 "features naming js" "$(feat js)"
  case_ 1 "features naming collab" "$(feat collab)"
  case_ 1 "features naming plugins" "$(feat plugins)"
  case_ 1 "features naming network" "$(feat network)"
  case_ 1 "features naming model-download" "$(feat model-download)"
  # The fork PRs' extra gates and the features the KatWork build leaves off.
  for g in $GATES; do
    case_ 1 "features naming $g" "$(feat "$g")"
  done
  case_ 1 "features naming font-download" "$(feat font-download)"
  case_ 1 "features naming self-update" "$(feat self-update)"
  case_ 1 "features naming scripting" "$(feat scripting)"
  case_ 1 "features naming heic" "$(feat heic)"
  case_ 1 "features naming heif" "$(feat heif)"
  case_ 1 "features naming rawnind-model" "$(feat rawnind-model)"
  case_ 1 "features naming ssip" "$(feat ssip)"
  # Name the excluded features independently of GATES so a missing gate fails a row.
  case_ 0 "a feature that only starts like patent-codecs" "$(feat patent-codecs-extra)"
  case_ 0 "the reduced shared audio profile" "$(feat 'craft-audio?/symphonia-core,craft-audio/lossless-encode')"
  case_ 0 "the shared HEIF metadata reader" "$(web_feat craft-heif/metadata)"
  case_ 0 "a video decoder and a still-image encoder" "$(web_feat 'craft-video/vp9-decode,craft-jpeg/encode')"
  for feature in patent-codecs soundcraft-engine/patent-codecs soundcraft-engine?/patent-codecs \
    h264 h264enc h264-decode h264-encode hevc hevcenc hevc-decode hevc-encode heic heif \
    aac aac-decode aac-encode ac3 ac3-decode ac3-encode eac3 eac3-encode \
    prores dnx dnxhd dnxhr apv apv-decode apv-encode mpeg2 mpeg2v mpeg2-decode mpeg2-encode \
    craft-audio/decode craft-audio?/decode craft-audio/decode-native craft-audio?/decode-native \
    craft-audio/encode craft-audio?/encode craft-audio/symphonia craft-audio?/symphonia \
    craft-audio/rayon craft-audio?/rayon craft-heif/decode craft-heif?/decode; do
    case_ 1 "features naming $feature among other features" "$(feat "denoise,$feature,mcp")"
    case_ 1 "web_features naming $feature among other features" "$(web_feat "denoise,$feature,mcp")"
  done
  for feature in whisper speech-download neural-voices download; do
    case_ 1 "features naming $feature among other features" "$(feat "denoise,$feature,mcp")"
    case_ 1 "web_features naming $feature among other features" "$(web_feat "denoise,$feature,mcp")"
  done
  case_ 1 "features naming default" "$(feat default)"
  case_ 1 "web_features naming default" "$(echo "$ok" | sed 's|apps/soundcraft-web - -|apps/soundcraft-web default -|')"
  case_ 1 "a dependency's default" "$(feat soundcraft-engine/default)"
  case_ 1 "an optional dependency's default" "$(feat soundcraft-engine?/default)"
  case_ 1 "web_features naming a dependency's default" "$(echo "$ok" | sed 's|apps/soundcraft-web - -|apps/soundcraft-web soundcraft-engine/default -|')"
  case_ 1 "web_features naming an optional dependency's default" "$(echo "$ok" | sed 's|apps/soundcraft-web - -|apps/soundcraft-web soundcraft-engine?/default -|')"
  case_ 1 "a gate through a dependency" "$(feat soundcraft-engine/plugin-hosts)"
  case_ 1 "a gate through an optional dependency" "$(feat soundcraft-engine?/plugin-hosts)"
  case_ 1 "web_features naming a gate through a dependency" "$(echo "$ok" | sed 's|apps/soundcraft-web - -|apps/soundcraft-web soundcraft-engine/plugins -|')"
  case_ 1 "an unknown app with its matching fork" "$(echo "$ok" | sed 's/^soundcraft /noisecraft /;s|Minniesse/soundcraft|Minniesse/noisecraft|')"
  case_ 1 "another app's fork" "$(echo "$ok" | sed 's|Minniesse/soundcraft|Minniesse/gridcraft|')"
  case_ 1 "the upstream repo" "$(echo "$ok" | sed 's|Minniesse/soundcraft|storytold/soundcraft|')"
  case_ 1 "a duplicate app" "$(printf '%s\n%s' "$ok" "$ok")"
  case_ 1 "an empty feature item" "$(feat denoise,,)"
  THAI=soundcraft case_ 1 "a - thai_gate for an app on the test list" "$ok"
  THAI=soundcraft case_ 0 "a thai_gate for an app on the test list" "$(echo "$ok" | sed 's/ -$/ soundcraft-text::thai_gate/')"
  nbsp=$(printf '\302\240')
  case_ 1 "nonbreaking space in features" "$(feat "plugin-hosts$nbsp")"
  case_ 1 "nonbreaking space in web_features" "$(web_feat "plugins$nbsp")"
  case_ 1 "a noncanonical dependency name" "$(feat 'SoundCraft-engine/networking')"
  case_ 1 "a noncanonical dependency feature" "$(web_feat 'soundcraft-engine?/NetWorking')"
  case_ 0 "a canonical weak dependency feature" "$(feat 'soundcraft-engine?/networking')"
  case_ 1 "FilmCraft CLI whisper" "filmcraft https://github.com/Minniesse/filmcraft $c filmcraft-cli filmcraft-cli whisper apps/filmcraft-web - -"
  case_ 1 "a dependency enabling speech-download" "$(feat 'filmcraft-engine/speech-download')"
  case_ 1 "web_features enabling neural-voices" "$(web_feat 'filmcraft-engine?/neural-voices')"
  case_ 1 "a dependency enabling the HTTPS downloader" "$(feat 'filmcraft-speech/download')"
  case_ 1 "an invalid cli_package" "$(echo "$ok" | sed 's/ soundcraft-cli / Bad.package /')"
  case_ 1 "an invalid cli_bin" "$(echo "$ok" | sed 's| soundcraft-cli - | ../soundcraft-cli - |')"
  case_ 1 "an invalid web_dir" "$(echo "$ok" | sed 's| apps/soundcraft-web | ../../etc |')"
  case_ 1 "an invalid optional thai_gate" "$(echo "$ok" | sed 's/ -$/ soundcraft-text:thai_gate/')"
  THAI=soundcraft case_ 1 "a malformed required thai_gate" "$(echo "$ok" | sed 's/ -$/ soundcraft-text:thai_gate/')"
  THAI=soundcraft case_ 1 "a CRLF row with a missing required thai_gate" "$(printf '%s\r' "$ok")"
  case_ 1 "a CRLF row" "$(printf '%s\r' "$ok")"
  case_ 1 "a CRLF comment" "$(printf '%s\r' '# comment')"
  case_ 1 "a missing cli_package" "$(echo "$ok" | sed 's/ soundcraft-cli / - /')"
  case_ 1 "a missing cli_bin" "$(echo "$ok" | sed 's/ soundcraft-cli - / - - /')"
  case_ 0 "a canonical dep feature" "$(feat dep:networking)"
  case_ 1 "a gate through dep syntax" "$(feat dep:plugins)"
  case_ 1 "a bridge row naming build inputs" "katwork-bridge https://github.com/Minniesse/katwork-bridge $c - - - apps/bridge - -"

  complete_apps="wordcraft gridcraft pdfcraft deckcraft designcraft vectorcraft figcraft photocraft lightcraft cadcraft filmcraft effectcraft soundcraft"
  complete=$(
    for a in $complete_apps; do
      echo "$a https://github.com/Minniesse/$a $c $a-cli $a-cli - apps/$a-web - -"
    done
  )
  for a in $complete_apps; do
    FILL=0 case_ 1 "a lock missing only $a" "$(printf '%s\n' "$complete" | awk -v app="$a" '$1 != app')"
  done

  mkdir "$dir/profiles"
  printf '%s\n' 'pdfcraft-cli native mcp pdfcraft-js present' 'pdfcraft-web wasm32 - pdfcraft-js present' > "$dir/profiles/pdfcraft.tsv"
  pdf="pdfcraft https://github.com/Minniesse/pdfcraft $c pdfcraft-cli pdfcraft-cli mcp apps/pdfcraft-web - -"
  PROFILE_APPS=pdfcraft PROFILE_DIR="$dir/profiles" case_ 0 "the pinned CLI and web profile" "$pdf"
  PROFILE_APPS=pdfcraft PROFILE_DIR="$dir/profiles" case_ 1 "CLI features drifting from the pinned profile" "$(echo "$pdf" | sed 's/ mcp / mcp,speech /')"
  PROFILE_APPS=pdfcraft PROFILE_DIR="$dir/profiles" case_ 1 "web features drifting from the pinned profile" "$(echo "$pdf" | sed 's|- -$|speech -|')"
  PROFILE_APPS=pdfcraft PROFILE_DIR="$dir/profiles" case_ 1 "features in an app without a pinned profile" "$(printf '%s\n%s' "$pdf" "$(feat denoise)")"
  PROFILE_APPS=pdfcraft PROFILE_DIR="$dir/profiles" case_ 1 "web features in an app without a pinned profile" "$(printf '%s\n%s' "$pdf" "$(web_feat denoise)")"
  mkdir "$dir/incomplete"
  printf '%s\n' 'pdfcraft-cli native mcp pdfcraft-js present' > "$dir/incomplete/pdfcraft.tsv"
  PROFILE_APPS=pdfcraft PROFILE_DIR="$dir/incomplete" case_ 1 "a missing required profile row" "$pdf"
  PROFILE_APPS=pdfcraft PROFILE_DIR="$dir/absent" case_ 1 "an unavailable required profile" "$pdf"

  # Use the CI entry point, with curl serving profiles from the fixture's fork and commit paths.
  mkdir -p "$dir/bin" || return 1
  cat > "$dir/bin/curl" <<'EOF'
#!/bin/sh
set -u
while [ "$#" -gt 3 ]; do shift; done
[ "$1" = --output ] || exit 2
case "$3" in
  https://raw.githubusercontent.com/Minniesse/*)
    cp "$FIXTURE_PROFILES/${3#https://raw.githubusercontent.com/Minniesse/}" "$2" ;;
  *) exit 2 ;;
esac
EOF
  chmod +x "$dir/bin/curl" || return 1
  # Each expected profile needs a nonempty feature list on one target to catch a skipped fork.
  profiled_lock=$complete
  for a in wordcraft pdfcraft deckcraft filmcraft vectorcraft figcraft photocraft lightcraft effectcraft soundcraft; do
    case "$a" in
      pdfcraft) features=mcp ;;
      lightcraft) features=denoise ;;
      *) features=fixture ;;
    esac
    download="$dir/downloads/$a/$c/scripts"
    mkdir -p "$download" || return 1
    printf '%s\n' "$a-cli native $features fixture-crate present" "$a-web wasm32 - fixture-crate present" > "$download/katwork-profile.tsv"
    profiled_lock=$(printf '%s\n' "$profiled_lock" | sed "s|$a-cli - apps/$a-web|$a-cli $features apps/$a-web|")
  done
  echo 'lightcraft-engine native - lightcraft-fetch present' >> "$dir/downloads/lightcraft/$c/scripts/katwork-profile.tsv"
  echo 'photocraft-web-boot wasm32 - photocraft-plugins absent' >> "$dir/downloads/photocraft/$c/scripts/katwork-profile.tsv"
  FILL=0 MODE=--check-profiles case_ 0 "profile mode accepts the ten pinned profiles" "$profiled_lock"
  FILL=0 MODE=--check-profiles case_ 1 "profile mode rejects missing PdfCraft mcp" "$(echo "$profiled_lock" | sed 's/ mcp / - /')"
  FILL=0 MODE=--check-profiles case_ 1 "profile mode rejects LightCraft engine in place of CLI" \
    "$(echo "$profiled_lock" | sed 's/ lightcraft-cli lightcraft-cli denoise / lightcraft-engine lightcraft-cli - /')"
  FILL=0 MODE=--check-profiles case_ 1 "profile mode rejects a different CLI binary" \
    "$(echo "$profiled_lock" | sed 's/ lightcraft-cli lightcraft-cli / lightcraft-cli lightcraft-engine /')"
  FILL=0 MODE=--check-profiles case_ 1 "profile mode rejects PhotoCraft auxiliary web directory" \
    "$(echo "$profiled_lock" | sed 's| apps/photocraft-web | apps/photocraft-web-boot |')"

  # The local-directory mode reads <dir>/<app>.tsv, which the image build fills from each fetched checkout.
  mkdir "$dir/flat" || return 1
  for a in $PROFILE_APPS; do cp "$dir/downloads/$a/$c/scripts/katwork-profile.tsv" "$dir/flat/$a.tsv" || return 1; done
  # A sentinel curl and wget stand first on PATH for every dir-mode case and log each call: the mode is offline.
  mkdir "$dir/nonet" || return 1
  for tool in curl wget; do
    printf '#!/bin/sh\necho "%s $*" >> "%s"\nexit 1\n' "$tool" "$dir/net-calls" > "$dir/nonet/$tool" || return 1
    chmod +x "$dir/nonet/$tool" || return 1
  done
  : > "$dir/net-calls"
  OLDPATH=$PATH; PATH="$dir/nonet:$PATH"
  PROFILE_FLAT="$dir/flat" FILL=0 MODE=--check-profiles-dir case_ 0 "dir mode accepts a directory holding every profile" "$profiled_lock"
  PROFILE_FLAT="$dir/flat" FILL=0 MODE=--check-profiles-dir case_ 1 "dir mode rejects a drifted feature row" \
    "$(echo "$profiled_lock" | sed 's/ mcp / - /')"
  mkdir "$dir/flat-missing" || return 1
  for a in $PROFILE_APPS; do [ "$a" = filmcraft ] || cp "$dir/flat/$a.tsv" "$dir/flat-missing/$a.tsv"; done
  PROFILE_FLAT="$dir/flat-missing" FILL=0 MODE=--check-profiles-dir case_ 1 "dir mode rejects a missing app file" "$profiled_lock"
  PROFILE_FLAT="$dir/absent" FILL=0 MODE=--check-profiles-dir case_ 1 "dir mode rejects an absent directory" "$profiled_lock"
  # A directory name holding a literal backslash-t is read as written, never as a tab.
  mkdir "$dir/p\\tq" "$dir/p	q" || return 1
  cp "$dir"/flat/*.tsv "$dir/p	q/" || return 1
  PROFILE_FLAT="$dir/p\\tq" FILL=0 MODE=--check-profiles-dir case_ 1 "dir mode does not decode a literal backslash-t into a tab" "$profiled_lock"
  cp "$dir"/flat/*.tsv "$dir/p\\tq/" || return 1
  PROFILE_FLAT="$dir/p\\tq" FILL=0 MODE=--check-profiles-dir case_ 0 "dir mode reads a directory named with a literal backslash-t" "$profiled_lock"
  # A relative lock named like an awk assignment (name=value) is a file, not an assignment.
  self=$(cd "$(dirname "$0")" && pwd)/$(basename "$0")
  mkdir "$dir/rel" || return 1
  printf '%s\n' "$profiled_lock" > "$dir/rel/name=value" || return 1
  (cd "$dir/rel" && sh "$self" --check-profiles-dir "$dir/flat" name=value < /dev/null > "$dir/out" 2>&1); got=$?
  if [ "$got" != 0 ]; then echo "self-test FAIL: dir mode on a relative lock named name=value (want 0, got $got)"; sed 's/^/  /' "$dir/out"; failed=1; fi
  PATH=$OLDPATH
  if [ -s "$dir/net-calls" ]; then echo "self-test FAIL: dir mode ran a network command"; sed 's/^/  /' "$dir/net-calls"; failed=1; fi

  printf '%s\n' 'pdfcraft-cli native 01 pdfcraft-js present' 'pdfcraft-web wasm32 01 pdfcraft-js present' > "$dir/downloads/pdfcraft/$c/scripts/katwork-profile.tsv"
  numeric_lock=$(echo "$profiled_lock" | sed 's| mcp apps/pdfcraft-web - | 01 apps/pdfcraft-web 01 |')
  FILL=0 MODE=--check-profiles case_ 0 "profile mode accepts the literal feature 01" "$numeric_lock"
  FILL=0 MODE=--check-profiles case_ 1 "profile mode distinguishes CLI feature 1 from 01" \
    "$(echo "$numeric_lock" | sed 's| 01 apps/pdfcraft-web | 1 apps/pdfcraft-web |')"
  FILL=0 MODE=--check-profiles case_ 1 "profile mode distinguishes web feature 1 from 01" \
    "$(echo "$numeric_lock" | sed 's| apps/pdfcraft-web 01 | apps/pdfcraft-web 1 |')"

  FILL=0 case_ 1 "a lock missing twelve apps" "$ok"
  FILL=0 case_ 1 "the empty lock" ""
  FILL=0 MODE=--allow-missing case_ 0 "the empty lock, missing rows allowed" ""
  FILL=0 MODE=--allow-missing case_ 1 "a gate, missing rows allowed" "$(feat plugins)"
  FILL=0 MODE=--allow-missing case_ 1 "eight columns, missing rows allowed" "$(echo "$ok" | sed 's/ -$//')"
  MODE=--allow-missing case_ 1 "every app has a row, missing rows allowed" "$ok"
  if [ "$failed" = 0 ]; then echo "check-craft-lock self-test: ok"; fi
  return "$failed"
}

case "${1:-}" in
  --self-test) self_test ;;
  --check-profiles) check_profiles "${2:-$(dirname "$0")/../docker/craft-binaries.lock}" ;;
  --check-profiles-dir) check_profiles_dir "${2:?usage: --check-profiles-dir <dir> [lock]}" "${3:-$(dirname "$0")/../docker/craft-binaries.lock}" ;;
  --allow-missing) check "${2:-$(dirname "$0")/../docker/craft-binaries.lock}" --allow-missing ;;
  -*) echo "usage: $0 [--self-test | [--allow-missing | --check-profiles] lock]" >&2; exit 2 ;;
  *) check "${1:-$(dirname "$0")/../docker/craft-binaries.lock}" ;;
esac
