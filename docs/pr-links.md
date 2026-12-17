# Open a PR from another app on macOS

The macOS app accepts `prmarmot://github.com/OWNER/REPO/pull/123` for the
GitHub host you’re signed in to. It doesn’t take over ordinary GitHub links.
If you need to sign in, open the link again afterwards.

## A bookmark for the current PR

Create a bookmark called **Read in PR Marmot** and paste this entire line as
its address. Click it on a github.com PR page. The bookmark uses the current
address locally, without a network request. The browser may ask permission to
open the app the first time. PR Marmot then reads the PR from GitHub.

```js
javascript:(()=>{const m=location.pathname.match(/^\/([\w.-]+\/[\w.-]+\/pull\/[1-9]\d{0,18})(?:\/|$)/);if(location.origin!=="https://github.com"||!m)return alert("Open a github.com pull request first.");location.href="prmarmot://github.com/"+m[1]})()
```

## Optional: route links from Mail or Slack

If [Finicky 4.2.2](https://github.com/johnste/finicky/releases/tag/v4.2.2) is
your default browser, adapt `~/.finicky.js` below. Replace Safari with your
usual browser. Only plain PR and Files links from other identified apps are
rewritten. Links from PR Marmot stay in the browser to prevent a loop.
This applies to links macOS sends to Finicky, not navigation inside a tab.
Checked against the [v4 configuration guide](https://github.com/johnste/finicky/wiki/Configuration-%28v4%29);
**not tested with Finicky on a Mac**.

```js
const marmot = "dev.oliverkriska.prmarmot";
const pr = /^https:\/\/github\.com\/[\w.-]+\/[\w.-]+\/pull\/[1-9]\d{0,18}(?:\/files)?$/;
export default {
  defaultBrowser: "Safari",
  rewrite: [{
    match: (url, { opener }) => Boolean(opener?.bundleId) &&
      opener.bundleId !== marmot && pr.test(url.href),
    url: url => "prmarmot://github.com" + url.pathname.replace(/\/files$/, ""),
  }],
  handlers: [{ match: url => url.protocol === "prmarmot:", browser: marmot }],
};
```

Linux builds don’t register a scheme. A Linux package would need a `.desktop`
entry with `MimeType=x-scheme-handler/prmarmot;`, an `Exec` accepting `%u`,
and a way to deliver the URL to the running app.
