/**
 * Prism grammar for Fugue source code blocks.
 *
 * Keep this in step with the implemented language surface and the TextMate
 * grammar in editors/vscode/syntaxes/fugue.tmLanguage.json.
 */
export default function registerFugueLanguage(Prism) {
  if (Prism.languages.fugue) {
    return;
  }

  Prism.languages.fugue = {
    comment: [
      {
        pattern: /\/\/[^\n\r]*/,
        greedy: true,
      },
      {
        pattern: /\/\*[\s\S]*?\*\//,
        greedy: true,
      },
    ],
    string: {
      pattern: /"(?:\\.|[^"\\])*"/,
      greedy: true,
    },
    annotation: {
      pattern: /@[A-Za-z_][A-Za-z0-9_]*/,
      alias: 'decorator',
    },
    number: /\b\d+(?:\.\d+)?(?:ns|us|ms|s)?\b/,
    keyword:
      /\b(?:import|use|as|in|module|input|output|node|clock|signal|state|event|on|action|do|expand|record|structure|let|deploy|place|edge|asset|if|else|return|test|using|virtual|emit|advance|assert|capability)\b/,
    boolean: /\b(?:true|false)\b/,
    builtin:
      /\b(?:Signal|Event|Action|List|Duration|Unit|String|Bool|F64|I64|Audio|Gdtf|Option|Result)\b/,
    operator: /<-|->|=>|::|\|>|==|!=|<=|>=|&&|\|\||[=<>+\-*/!]/,
    punctuation: /[{}[\]();,.]/,
  };
}
