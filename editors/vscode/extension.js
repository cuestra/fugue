'use strict';

const vscode = require('vscode');
const {
  LanguageClient,
  TransportKind,
} = require('vscode-languageclient/node');

let client;

async function activate(context) {
  const configuration = vscode.workspace.getConfiguration('fugue');
  const command = configuration.get('serverPath', 'fugue');
  const extraArgs = configuration.get('serverArgs', []);

  const serverOptions = {
    command,
    args: ['lsp', ...extraArgs],
    transport: TransportKind.stdio,
  };
  const clientOptions = {
    documentSelector: [
      { scheme: 'file', language: 'fugue' },
      { scheme: 'untitled', language: 'fugue' },
    ],
    synchronize: {
      configurationSection: 'fugue',
    },
  };

  client = new LanguageClient(
    'fugue',
    'Fugue',
    serverOptions,
    clientOptions,
  );
  context.subscriptions.push({
    dispose: () => {
      if (client) {
        void client.stop();
      }
    },
  });
  await client.start();
}

function deactivate() {
  if (client) {
    return client.stop();
  }
  return undefined;
}

module.exports = { activate, deactivate };
