export const money = new Intl.NumberFormat(undefined, { style: 'currency', currency: 'USD' });
export const count = new Intl.NumberFormat();
export const compact = new Intl.NumberFormat(undefined, { notation: 'compact' });
export const percent = new Intl.NumberFormat(undefined, { style: 'percent' });
export const signed = new Intl.NumberFormat(undefined, {
  style: 'percent',
  signDisplay: 'exceptZero',
});
export const hours = new Intl.NumberFormat(undefined, { maximumFractionDigits: 1 });
export const date = new Intl.DateTimeFormat(undefined, { day: 'numeric', month: 'short' });
export const sinceFormat = new Intl.DateTimeFormat(undefined, {
  day: 'numeric',
  month: 'short',
  hour: 'numeric',
  minute: '2-digit',
});
export const dateTime = new Intl.DateTimeFormat(undefined, {
  weekday: 'short',
  hour: 'numeric',
  minute: '2-digit',
});
