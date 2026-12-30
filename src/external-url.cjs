const PROJECT_PATH = "/wenbin-wb/orbitdesk";

function isAllowedProjectUrl(rawUrl) {
  let parsed;
  try {
    parsed = new URL(String(rawUrl || ""));
  } catch {
    return false;
  }
  if (parsed.protocol !== "https:" ||
      parsed.hostname !== "github.com" ||
      parsed.username ||
      parsed.password) {
    return false;
  }
  return parsed.pathname === PROJECT_PATH ||
    parsed.pathname.startsWith(`${PROJECT_PATH}/`);
}

module.exports = { isAllowedProjectUrl };
