import { en } from './en';
import { ko, type MessageKey } from './ko';

export type { MessageKey };
export type Locale = 'ko' | 'en';

const DICTS: Record<Locale, Record<MessageKey, string>> = { ko, en };

export function translator(locale: Locale) {
  const dict = DICTS[locale];
  /** 사전에 없는 열쇠는 null — 부르는 쪽이 부호를 그대로 보일지 고른다 */
  const maybe = (key: string): string | null => (Object.prototype.hasOwnProperty.call(dict, key) ? dict[key as MessageKey] : null);
  const t = (key: MessageKey, params: Record<string, string | number> = {}) => dict[key].replace(/\{(\w+)\}/g, (_m, name: string) => String(params[name] ?? `{${name}}`));
  return { t, maybe };
}
