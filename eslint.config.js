// ESLint flat config. Canonical for all Strata repositories.
// Rules: docs/rules/codestyle-typescript.md. Formatting belongs to Prettier, so no style rules here.
// Changing this file changes a rule: open the PR with the `rules` label.
// Satellites import a synced copy from .strata/ and set their own `tsconfigRootDir`.
import js from "@eslint/js";
import { defineConfig, globalIgnores } from "eslint/config";
import jsdoc from "eslint-plugin-jsdoc";
import tseslint from "typescript-eslint";

export default defineConfig([
  globalIgnores(["**/coverage/", "**/dist/", "**/node_modules/", "**/target/"]),
  {
    files: ["**/*.{js,mjs,cjs}"],
    extends: [js.configs.recommended],
  },
  {
    files: ["**/*.{ts,tsx,mts,cts}"],
    extends: [
      js.configs.recommended,
      tseslint.configs.strictTypeChecked,
      tseslint.configs.stylisticTypeChecked,
      jsdoc.configs["flat/recommended-typescript-error"],
    ],
    languageOptions: {
      parserOptions: { projectService: true, tsconfigRootDir: import.meta.dirname },
    },
    rules: {
      eqeqeq: ["error", "always"],
      "no-console": "error", // log through the binding's logger
      "no-restricted-exports": ["error", { restrictDefaultExports: { direct: true } }], // named exports only
      "@typescript-eslint/consistent-type-imports": "error",
      "@typescript-eslint/explicit-module-boundary-types": "error",
      "@typescript-eslint/switch-exhaustiveness-check": "error",
      // Exported API is documented (TSDoc), like `missing_docs` in Rust.
      "jsdoc/require-jsdoc": [
        "error",
        {
          publicOnly: true,
          require: { ClassDeclaration: true, FunctionDeclaration: true, MethodDefinition: true },
          contexts: ["TSInterfaceDeclaration", "TSTypeAliasDeclaration", "TSEnumDeclaration"],
        },
      ],
    },
  },
  {
    files: ["**/*.test.{ts,tsx}", "**/tests/**"],
    rules: { "jsdoc/require-jsdoc": "off" },
  },
]);
