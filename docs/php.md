# Calling it from PHP

How to run `zm-discover` from a web application, such as ZoneMinder's, and read what it prints. The [output](output.md)
and the [options](usage.md) are described elsewhere; this page is about doing it safely.

Three things can go wrong:

- **The request** can smuggle in commands or options.
- **The scan** sends packets and logins from your server, takes minutes, and can be started again and again.
- **The answer** contains text that cameras chose. Anyone on the network can pretend to be a camera.

## Rules

Starting it:

1. Start it with `proc_open` and a **list** of arguments, which needs PHP 7.4. That runs no shell, so nothing has to be
   quoted. Never build a command line for `exec`, `shell_exec`, `system`, `passthru` or backticks, not even with
   `escapeshellarg`.
2. Fix the program's path in your code or configuration. Never take it, or the subcommand, from the request.
3. Write `--option=value`, in one argument. A value that begins with `-` then can't become an option.
4. Let a request choose a network, an address and a login, and nothing else. Check each one, as below. Never pass on
   `--zm-config`, `--mac-list` or `--attempts-file`, which name files, nor `--large`, `--show-passwords` or
   `--no-zoneminder`.
5. Give the password on standard input, never as an argument: arguments show in `ps`. Refuse one with a line break,
   because the tool reads only the first line, and the cut-off password would count as a wrong login at the camera.
6. Give it an empty environment and the working directory `/`.

Who may start it, and how often:

7. Only a signed-in user who may edit monitors, by POST, with your CSRF token. A scan run by a `GET`, or by a page
   anyone can load, lets a stranger make your server probe its network.
8. One scan at a time, with a lock. Two scans also get in each other's way: they need the same UDP ports.
9. Set your own time limit. PHP's `max_execution_time` doesn't count time spent waiting for a program. Stop the tool
   when the time is up or the browser has gone.
10. Keep the networks small. A /24 takes seconds to a minute; a /20 behind a router takes
    [seven minutes](usage.md#which-networks).

Logins:

11. A login given with `-u` is sent to **every** device found that asks for one, and some protocols send it
    unencrypted. For one camera's password use `inspect`, not `scan`.
12. Decide whether your users want [factory logins](usage.md#logins) tried in their name. If not, pass
    `--no-factory-logins`.
13. The limit of two refused factory logins needs the attempts file. The web server's user often has no home
    directory, and then no factory login is tried at all. Give it a directory of its own and name the file with
    `--attempts-file`. Nobody else should be able to write there.
14. Don't pass `--show-passwords`. Without it no password reaches PHP or the browser.

Reading the answer:

15. Read line by line and limit the length of a line. Decode each with `JSON_THROW_ON_ERROR` and a small depth.
16. Ignore events and fields you don't know. The format has no version yet.
17. A scan is complete only if a `finished` event came **and** the exit code is 0.
18. Treat every string as hostile: `manufacturer`, `model`, `firmware`, `serial`, `name`, `evidence`, `note`,
    `message`, `mac_vendor`, `url`, `onvif_url`, and the names of ZoneMinder's own monitors.
    - In HTML, escape it with `htmlspecialchars`. In JavaScript, use `textContent`, not `innerHTML`.
    - In SQL, use placeholders.
    - In logs, remove control characters first. JSON decoding brings line breaks and escape codes back.
    - Never put it in a command line, a file name or an `include`.
19. Before a stream's `url` becomes a link or a monitor, check its scheme and that its host is the camera's own `ip`.
    Otherwise a fake camera could point ZoneMinder at another machine, or put `javascript:` behind a link.
20. Don't show standard error to the user. Log it. It can contain text from cameras and paths on your server.
21. If the browser sends a found camera back to be saved, check it again then. What the browser sends is as
    untrusted as what the camera sent.

## Example

It needs PHP 8.0 on Linux, and a directory that only the web server's user can write to:

```sh
install -d -o www-data -g www-data -m 700 /var/lib/zm-discover
```

```php
<?php
declare(strict_types=1);

const ZM_DISCOVER = '/usr/local/bin/zm-discover';
const ZM_DISCOVER_STATE = '/var/lib/zm-discover';
const ZM_DISCOVER_MAX_LINE = 1 << 20;

/** A private network no larger than a /24, such as 192.168.50.0/24. */
function zm_subnet(string $s): string {
  if (!preg_match('{\A(\d{1,3}(?:\.\d{1,3}){3})/(\d{1,2})\z}', $s, $m)
      || filter_var($m[1], FILTER_VALIDATE_IP, FILTER_FLAG_IPV4) === false
      || (int)$m[2] < 24 || (int)$m[2] > 32) {
    throw new InvalidArgumentException('not a network this page scans');
  }
  return $s; // the tool itself refuses networks that aren't private
}

function zm_ip(string $s): string {
  if (filter_var($s, FILTER_VALIDATE_IP, FILTER_FLAG_IPV4) === false) {
    throw new InvalidArgumentException('not an IPv4 address');
  }
  return $s;
}

/** Arguments and standard input for a login. */
function zm_login(string $username, string $password): array {
  if (!preg_match('/\A[\x20-\x7e]{1,64}\z/', $username)) {
    throw new InvalidArgumentException('bad user name');
  }
  if ($password === '' || strlen($password) > 256 || preg_match('/[\r\n\0]/', $password)) {
    throw new InvalidArgumentException('bad password');
  }
  return [["--username=$username"], "$password\n"];
}

/**
 * Runs the tool and calls $on_event with each event, as an array, while the scan runs.
 * Throws if the scan didn't run to its end.
 */
function zm_discover(array $args, ?string $stdin, int $seconds, callable $on_event): void {
  $lock = fopen(ZM_DISCOVER_STATE . '/lock', 'c');
  if (!$lock || !flock($lock, LOCK_EX | LOCK_NB)) {
    throw new RuntimeException('another scan is running');
  }
  // The tool inherits the lock, so it stays taken while a scan outlives this request.
  $command = array_merge([ZM_DISCOVER], $args, ['--attempts-file=' . ZM_DISCOVER_STATE . '/attempts.json']);
  $errors = tmpfile(); // a file, so that a full pipe can never stall the tool
  $proc = proc_open($command, [
    0 => $stdin === null ? ['file', '/dev/null', 'r'] : ['pipe', 'r'],
    1 => ['pipe', 'w'],
    2 => $errors,
  ], $pipes, '/', []);
  if (!is_resource($proc)) {
    throw new RuntimeException('could not start zm-discover');
  }
  $finished = false;
  $problem = null;
  try {
    if ($stdin !== null) {
      fwrite($pipes[0], $stdin);
      fclose($pipes[0]);
    }
    $out = $pipes[1];
    stream_set_blocking($out, false);
    $deadline = time() + $seconds;
    $buffer = '';
    while (!feof($out)) {
      $left = $deadline - time();
      if ($left <= 0) throw new RuntimeException('the scan took too long');
      if (connection_aborted()) throw new RuntimeException('the browser has gone');
      $read = [$out];
      $none = null;
      if (!stream_select($read, $none, $none, min($left, 5))) continue;
      $buffer .= (string)fread($out, 65536);
      while (($end = strpos($buffer, "\n")) !== false) {
        $line = substr($buffer, 0, $end);
        $buffer = substr($buffer, $end + 1);
        $event = json_decode($line, true, 16, JSON_THROW_ON_ERROR);
        if (!is_array($event) || !is_string($event['event'] ?? null)) {
          throw new RuntimeException('not an event');
        }
        if ($event['event'] === 'finished') $finished = true;
        $on_event($event);
      }
      if (strlen($buffer) > ZM_DISCOVER_MAX_LINE) throw new RuntimeException('line too long');
    }
  } catch (Throwable $e) {
    $problem = $e;
  }
  // Stops it if it is still running. If PHP dies before this, the tool stops at its next line of output.
  if ($problem) proc_terminate($proc);
  $code = proc_close($proc); // waits for it to end
  rewind($errors);
  $said = preg_replace('/[^\x20-\x7e\n]/', '?', (string)fread($errors, 4096));
  if ($said !== '') error_log($said);
  if ($problem) throw $problem;
  if ($code !== 0 || !$finished) {
    throw new RuntimeException('the scan failed'); // the reason is in the log, not for the browser
  }
}

/** For HTML. */
function zm_text(mixed $s): string {
  return is_scalar($s) ? htmlspecialchars((string)$s, ENT_QUOTES | ENT_SUBSTITUTE, 'UTF-8') : '';
}

/** A stream's address, or null if it isn't one of this camera's. */
function zm_stream_url(array $camera, mixed $url): ?string {
  if (!is_string($url) || strlen($url) > 2048 || preg_match('/[\x00-\x20\x7f"\'<>\\\\]/', $url)) return null;
  $parts = parse_url($url);
  if (!is_array($parts) || isset($parts['user']) || isset($parts['pass'])) return null;
  if (!in_array($parts['scheme'] ?? '', ['rtsp', 'http', 'https', 'neolink'], true)) return null;
  if (!is_string($camera['ip'] ?? null) || ($parts['host'] ?? '') !== $camera['ip']) return null;
  return $url;
}

/** A USB camera's device path, or null. */
function zm_device(array $camera): ?string {
  $path = $camera['usb']['stable_path'] ?? $camera['usb']['device'] ?? null;
  if (!is_string($path) || !preg_match('{\A/dev/[A-Za-z0-9_./-]{1,200}\z}', $path)
      || str_contains($path, '..')) return null;
  return $path;
}
```

Using it, after your own checks of the user and the CSRF token:

```php
$args = ['scan', '--no-factory-logins', '--subnet=' . zm_subnet($_POST['subnet'])];
$stdin = null;
if (($_POST['username'] ?? '') !== '') {
  [$login, $stdin] = zm_login($_POST['username'], $_POST['password'] ?? '');
  $args = array_merge($args, $login);
}

$cameras = [];
zm_discover($args, $stdin, 120, function (array $event) use (&$cameras) {
  if ($event['event'] === 'camera' && count($cameras) < 1024) $cameras[] = $event;
});

foreach ($cameras as $c) {
  echo '<tr><td>', zm_text($c['ip'] ?? $c['usb']['device'] ?? ''), '</td><td>',
    zm_text($c['manufacturer'] ?? ''), ' ', zm_text($c['model'] ?? ''), '</td><td>';
  foreach ($c['streams'] ?? [] as $s) {
    $url = zm_stream_url($c, $s['url'] ?? null);
    if ($url !== null) echo zm_text($url), '<br>';
  }
  echo '</td></tr>';
}
```

For one camera: `['inspect', zm_ip($_POST['ip'])]` in place of the `scan` arguments. `inspect` takes the address
without an option name, which is safe because `zm_ip` lets nothing through that begins with `-`.

To show cameras as they are found, send each one to the browser from `$on_event` and call `flush()`. That is also
what lets PHP notice that the browser has gone.

## The server

- Run it as the web server's user, not as root and not with `sudo`. It [needs no root](../README.md). For USB
  cameras that user must be in the `video` group, and to see ZoneMinder's monitors it must be able to read `zm.conf`.
- `proc_open` must not be in `disable_functions`.
- Under systemd with `PrivateTmp`, or under SELinux or AppArmor, the web server may be kept from the network or from
  `/var/lib/zm-discover`. The tool then prints warnings or fails; it doesn't work around the confinement.
