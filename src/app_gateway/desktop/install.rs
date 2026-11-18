use std::path::Path;

/// Public-certificate trust is a separate unprivileged operation. This script
/// only atomically installs the fixed socket binder after checking its bytes.
pub(super) fn install_script(source: &Path, expected: &str) -> Result<String, String> {
    if !source.is_absolute()
        || expected.len() != 64
        || !expected.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("Invalid bundled app helper.".into());
    }
    let source = source
        .to_str()
        .filter(|s| !s.contains('\0'))
        .ok_or("Invalid app helper path.")?;
    let quoted = format!("'{}'", source.replace('\'', "'\\''"));
    Ok(format!(
        r#"set -eu
umask 077
dir=/Library/PrivilegedHelperTools
target="$dir/com.smolmachines.studio.socket-helper"
[ ! -L /Library ] && [ "$(/usr/bin/stat -f %u /Library)" = 0 ]
mode=$(/usr/bin/stat -f %Lp /Library)
[ $((0$mode & 0022)) = 0 ]
[ "$(/bin/ls -lde /Library | /usr/bin/wc -l | /usr/bin/tr -d ' ')" = 1 ]
[ ! -L "$dir" ]
if [ ! -d "$dir" ]; then /bin/mkdir -m 755 "$dir"; fi
[ "$(/usr/bin/stat -f %u "$dir")" = 0 ]
[ "$(/bin/ls -lde "$dir" | /usr/bin/wc -l | /usr/bin/tr -d ' ')" = 1 ]
mode=$(/usr/bin/stat -f %Lp "$dir")
[ $((0$mode & 0022)) = 0 ]
if [ -e "$target" ] || [ -L "$target" ]; then
  [ -f "$target" ] && [ ! -L "$target" ] && [ "$(/usr/bin/stat -f %u "$target")" = 0 ]
  /usr/bin/codesign -d --verbose=2 "$target" 2>&1 | /usr/bin/grep -Fx 'Identifier=com.smolmachines.studio.socket-helper' >/dev/null
fi
stage=$(/usr/bin/mktemp "$dir/.smol-studio-apps.XXXXXX")
trap '/bin/rm -f "$stage"' EXIT
/bin/cp {quoted} "$stage"
[ -f "$stage" ] && [ ! -L "$stage" ]
actual=$(/usr/bin/shasum -a 256 "$stage" | /usr/bin/cut -d ' ' -f 1)
[ "$actual" = '{expected}' ]
/usr/bin/codesign --verify --strict "$stage"
/usr/bin/codesign -d --verbose=2 "$stage" 2>&1 | /usr/bin/grep -Fx 'Identifier=com.smolmachines.studio.socket-helper' >/dev/null
/bin/chmod -N "$stage"
/usr/sbin/chown root:wheel "$stage"
/bin/chmod 4755 "$stage"
/bin/mv -f "$stage" "$target"
"#
    ))
}
