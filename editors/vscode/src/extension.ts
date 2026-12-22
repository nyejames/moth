import { join } from 'node:path';
import { languages, window, workspace } from 'vscode';
import type { ExtensionContext } from 'vscode';
import { createDocuments, rootLanguages, semanticLegend } from './documents';
import { registerStructure } from './structure';

export async function activate(context: ExtensionContext): Promise<void> {
    const output = window.createOutputChannel('Moth', { log: true });
    context.subscriptions.push(output);

    const documents = await createDocuments(join(__dirname, 'assets'), message => output.warn(message));
    context.subscriptions.push(documents);
    const selector = rootLanguages.map(language => ({ language }));
    context.subscriptions.push(
        workspace.onDidChangeTextDocument(event => documents.change(event)),
        workspace.onDidCloseTextDocument(document => documents.close(document)),
        languages.registerDocumentSemanticTokensProvider(selector, {
            provideDocumentSemanticTokens: (document, token) => documents.tokens(document, token),
        }, semanticLegend),
        registerStructure(selector, (document, token) => documents.root(document, token)),
    );
}
