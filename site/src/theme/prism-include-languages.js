/**
 * Swizzled from @docusaurus/theme-classic's prism-include-languages.
 *
 * Loads the configured Prism languages and then registers Fugue, which is not
 * part of Prism's bundled language set.
 */
import siteConfig from '@generated/docusaurus.config';
import registerFugueLanguage from './prism-fugue';

export default function prismIncludeLanguages(PrismObject) {
  const {
    themeConfig: {prism},
  } = siteConfig;
  const {additionalLanguages} = prism;

  // Prism components work on the global Prism instance. Mount our instance
  // while the components load, then restore whatever was there before.
  const PrismBefore = globalThis.Prism;
  globalThis.Prism = PrismObject;

  additionalLanguages.forEach((lang) => {
    if (lang === 'php') {
      // eslint-disable-next-line global-require
      require('prismjs/components/prism-markup-templating.js');
    }
    // eslint-disable-next-line global-require, import/no-dynamic-require
    require(`prismjs/components/prism-${lang}`);
  });

  registerFugueLanguage(PrismObject);

  delete globalThis.Prism;
  if (typeof PrismBefore !== 'undefined') {
    globalThis.Prism = PrismObject;
  }
}
