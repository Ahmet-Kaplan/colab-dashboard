/**
 * Time-of-day formatting tied to the app language (TR/EN) rather than the OS locale, so a
 * Turkish UI on an English system shows 24h times and vice versa.
 */

// `Date#toLocaleTimeString(locale, opts)` builds a fresh Intl.DateTimeFormat on every call
// (~45 µs each), which dominated re-rendering long log lists. One formatter per
// (locale, seconds) pair produces identical output at a fraction of the cost.
const formatterCache = new Map<string, Intl.DateTimeFormat>();

// An Intl.DateTimeFormat freezes the time zone it was created with, so a cached formatter goes
// stale when the OS zone changes (travel, manual switch) while the app runs. Detecting that
// must be cheaper than rebuilding a formatter, and resolving the zone name means building one,
// so the check compares the zone's UTC offsets at two fixed instants (winter/summer of the same
// year), which differ for any zone switch that changes what a clock reads. Any change drops
// the whole cache.
let cachedZoneSignature: string | null = null;

function zoneSignature(): string {
  const year = new Date().getFullYear();
  return `${new Date(year, 0, 1).getTimezoneOffset()}|${new Date(year, 6, 1).getTimezoneOffset()}`;
}

function refreshTimeZone(): void {
  const sig = zoneSignature();
  if (sig !== cachedZoneSignature) {
    formatterCache.clear();
    cachedZoneSignature = sig;
  }
}

function clockFormatter(locale: string, seconds: boolean): Intl.DateTimeFormat {
  refreshTimeZone();
  const key = `${seconds ? 's' : 'm'}|${locale}`;
  let fmt = formatterCache.get(key);
  if (!fmt) {
    fmt = new Intl.DateTimeFormat(locale, {
      hour: '2-digit',
      minute: '2-digit',
      ...(seconds ? { second: '2-digit' } : {}),
    });
    formatterCache.set(key, fmt);
  }
  return fmt;
}

export function formatClockTime(
  iso: string | null | undefined,
  locale: string,
  opts: { seconds?: boolean } = {}
): string | null {
  if (!iso) return null;
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return clockFormatter(locale, opts.seconds !== false).format(d);
}

function dateTimeFormatter(locale: string): Intl.DateTimeFormat {
  refreshTimeZone();
  const key = `dt|${locale}`;
  let fmt = formatterCache.get(key);
  if (!fmt) {
    fmt = new Intl.DateTimeFormat(locale, {
      year: 'numeric',
      month: 'short',
      day: '2-digit',
      hour: '2-digit',
      minute: '2-digit',
    });
    formatterCache.set(key, fmt);
  }
  return fmt;
}

export function formatDateTime(iso: string | null | undefined, locale: string): string | null {
  if (!iso) return null;
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return dateTimeFormatter(locale).format(d);
}
