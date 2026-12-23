import {themes as prismThemes} from 'prism-react-renderer';
import type {Config} from '@docusaurus/types';
import type * as Preset from '@docusaurus/preset-classic';
import remarkExampleCode from './plugins/remark-example-code.mjs';

// This runs in Node.js - don't use client-side code here (browser APIs, JSX...).
const config: Config = {
  title: 'Fugue',
  tagline:
    'A Rust-native runtime for time-aware, heterogeneous dataflow shows and installations',
  favicon: 'img/logo.svg',

  // Future flags, see https://docusaurus.io/docs/api/docusaurus-config#future
  future: {
    v4: true,
  },

  url: 'https://fugue.cuestra.io',
  baseUrl: '/',

  organizationName: 'cuestra',
  projectName: 'fugue',

  // Fail the build on broken links and anchors.
  onBrokenLinks: 'throw',
  onBrokenAnchors: 'throw',

  i18n: {
    defaultLocale: 'en',
    locales: ['en'],
  },

  presets: [
    [
      'classic',
      {
        docs: {
          sidebarPath: './sidebars.ts',
          // Docs-only site: the docs live at /tutorial/, /reference/ and /cookbook/.
          routeBasePath: '/',
          // Link "Edit this page" to the public documentation sources.
          editUrl: 'https://github.com/cuestra/fugue/edit/main/site/',
          // Transclude canonical examples with ```fugue file="examples/...".
          remarkPlugins: [remarkExampleCode],
        },
        blog: false,
        theme: {
          customCss: './src/css/custom.css',
        },
      } satisfies Preset.Options,
    ],
  ],

  themes: [
    [
      '@easyops-cn/docusaurus-search-local',
      {
        hashed: true,
        indexDocs: true,
        indexBlog: false,
        indexPages: false,
        docsRouteBasePath: ['/'],
        language: ['en'],
        highlightSearchTermsOnTargetPage: true,
        explicitSearchResultPath: true,
        searchResultLimits: 8,
      },
    ],
  ],

  themeConfig: {
    image: 'img/social-card.png',
    metadata: [
      {name: 'author', content: 'Cuestra'},
      {
        name: 'keywords',
        content:
          'Fugue, show control, dataflow, installations, language reference, tutorial, cookbook, Cuestra',
      },
      {name: 'theme-color', content: '#0b1220'},
    ],
    colorMode: {
      defaultMode: 'light',
      respectPrefersColorScheme: true,
    },
    navbar: {
      title: 'Fugue',
      logo: {
        alt: 'Fugue logo',
        src: 'img/logo.svg',
      },
      items: [
        {to: '/tutorial/', label: 'Tutorial', position: 'left'},
        {to: '/reference/', label: 'Language reference', position: 'left'},
        {to: '/cookbook/', label: 'Cookbook', position: 'left'},
        {
          href: 'https://github.com/cuestra/fugue',
          label: 'GitHub',
          position: 'right',
        },
      ],
    },
    footer: {
      style: 'dark',
      links: [
        {
          title: 'Documentation',
          items: [
            {label: 'Tutorial', to: '/tutorial/'},
            {label: 'Language reference', to: '/reference/'},
            {label: 'Cookbook', to: '/cookbook/'},
          ],
        },
        {
          title: 'Source',
          items: [
            {
              label: 'GitHub repository',
              href: 'https://github.com/cuestra/fugue',
            },
          ],
        },
      ],
      copyright: `Copyright © ${new Date().getFullYear()} Cuestra. Built with Docusaurus.`,
    },
    docs: {
      sidebar: {
        hideable: true,
      },
    },
    prism: {
      theme: prismThemes.github,
      darkTheme: prismThemes.dracula,
      additionalLanguages: ['bash', 'json', 'rust', 'toml'],
    },
  } satisfies Preset.ThemeConfig,
};

export default config;
