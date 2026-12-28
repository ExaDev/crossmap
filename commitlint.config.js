export default {
  extends: ['@commitlint/config-conventional'],
  rules: {
    // Every type here has a section in sendforth.config.toml, so no commit releases without appearing in the notes.
    'type-enum': [2, 'always', ['feat', 'fix', 'perf', 'revert', 'refactor', 'docs', 'style', 'test', 'build', 'ci', 'chore']],
  },
};
