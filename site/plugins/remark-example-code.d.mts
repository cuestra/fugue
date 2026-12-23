export type ExampleCodeOptions = {
  file: string;
  lines?: string;
};

export type LoadedExampleCode = {
  content: string;
  label: string;
  relativePath: string;
};

export function parseExampleCodeMeta(
  meta: string | undefined,
): ExampleCodeOptions | null;
export function loadExampleCode(
  repoRoot: string,
  options: ExampleCodeOptions,
): LoadedExampleCode;

declare const remarkExampleCode: () => (
  tree: unknown,
  file: {path?: string},
) => void;

export default remarkExampleCode;
