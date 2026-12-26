<?php
// Runs ZoneMinder's probeNetwork(), unmodified, with stand-ins for the database and logger.
// /zm holds files taken from a ZoneMinder checkout by compare.sh.
namespace ZM {
  function Debug(...$a) {}
  function Info(...$a) {}
  function Warning($m) { fwrite(STDERR, "warning: $m\n"); }
  function Error($m) { fwrite(STDERR, "error: $m\n"); }
  function urlForLog($u) { return $u; }
  class Monitor { static function find(...$a) { return []; } }
  class Control { static function find_one(...$a) { return null; } }
}
namespace {
  define('ZM_PATH_ARP', '/usr/sbin/ip neigh');   // as the RPM and Debian builds set them
  define('ZM_PATH_ARP_SCAN', '/usr/sbin/arp-scan');
  define('ZM_PATH_IP', '/usr/sbin/ip');
  define('ZM_PATH_DATA', '/zm');
  define('ZM_PATH_OUI', '/usr/share/arp-scan/ieee-oui.txt');
  function translate($s) { return $s; }
  function canEdit(...$a) { return true; }
  set_include_path('/zm');
  require '/zm/networks.php';
  require '/zm/monitor_probe.php';
  if ($argc > 2) [, $_REQUEST['probe_username'], $_REQUEST['probe_password']] = $argv;
  foreach (probeNetwork() as $r) {
    echo json_encode(['ip' => $r['IP'], 'url' => $r['url'], 'user' => $r['camera']['monitor']['User'] ?? null,
      'pass' => $r['camera']['monitor']['Pass'] ?? null]), "\n";
  }
}
