export const main = 'https://openbitfun.com';
export const docs = 'https://docs.openbitfun.com';
export const repository = 'https://github.com/openBitFun/OpenBitFun';

export function documentationUrl(language, entryId) {
  const root = language === 'zh' ? '/zh/' : '/';
  return docs + root + (entryId ? 'reference/' + encodeURIComponent(entryId) + '/' : '');
}
