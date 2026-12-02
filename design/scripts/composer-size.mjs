// The composer's editor height, as every app computes it
// (design/components/composer.md). Pure, so it is tested here and ported
// as-is to Swift and Kotlin.
//
// The limits depend only on the space the transcript has, never on whether
// the chat is new or long: the old app sized new chats as "compact" no matter
// how much room there was, which is the bug this rule exists to prevent.

export function composerLimits(transcriptHeight, t) {
  const autoMax = Math.min(t.autoGrowMax, Math.max(t.autoGrowMin, Math.round(transcriptHeight * t.autoGrow)));
  const manualMax = Math.max(t.editorMin, transcriptHeight - t.transcriptReserve);
  return { autoMax: Math.min(autoMax, manualMax), manualMax };
}

// contentHeight: the text's natural height; manualHeight: the height the
// user dragged the grip to, or null.
export function editorHeight({ contentHeight, manualHeight = null, transcriptHeight }, t) {
  const { autoMax, manualMax } = composerLimits(transcriptHeight, t);
  const wanted = manualHeight ?? Math.min(contentHeight, autoMax);
  return Math.round(Math.min(manualMax, Math.max(t.editorMin, wanted)));
}

// Token values from the generated catalog data.
export function composerTokens(tokens) {
  const px = (k) => parseFloat(tokens.find((x) => x.key === k).light);
  return {
    editorMin: px('composer.editorMin'),
    autoGrowMin: px('composer.autoGrowMin'),
    autoGrowMax: px('composer.autoGrowMax'),
    transcriptReserve: px('composer.transcriptReserve'),
    autoGrow: Number(tokens.find((x) => x.key === 'composerRatio.autoGrow').light),
  };
}
