// The date on a library card: "Dec 12, 20:15", the year only when it is not this year; the
// full date for its tooltip.

const shortDate = new Intl.DateTimeFormat(undefined, {
  month: "short",
  day: "numeric",
  hour: "numeric",
  minute: "2-digit",
});
export const longDate = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

export const formatCardDate = (d: Date) => (d.getFullYear() === new Date().getFullYear() ? shortDate : longDate).format(d);
