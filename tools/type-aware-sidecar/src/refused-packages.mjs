const MAX_NAMED_PACKAGES = 5;

/**
 * The warning for packages whose files the read scope refused, or no warning
 * for an empty list. The names come last, because the protocol cuts the end
 * of a long warning.
 *
 * @param {string[]} packages
 * @returns {string[]}
 */
export const refusedPackageWarnings = (packages) => {
  if (packages.length === 0) return [];
  const named = packages.slice(0, MAX_NAMED_PACKAGES).join(", ");
  const rest = packages.length - MAX_NAMED_PACKAGES;
  const count = packages.length === 1 ? "1 package" : `${packages.length} packages`;
  return [
    `The type checker did not read the types of ${count} outside the project, for example in a global package store. Results that depend on these types can be incomplete, also with the status complete. To include them, install the packages inside the project. With pnpm, turn off the global virtual store and install again. Packages: ${named}${rest > 0 ? `, and ${rest} more` : ""}.`,
  ];
};
