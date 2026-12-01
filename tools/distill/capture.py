"""Capture varied UI screenshots for detector distillation.

Renders public websites and synthetic HTML UIs (see synth_ui.py) through the locally
installed Microsoft Edge via Playwright, at several viewports / DPRs / color schemes.
Fresh profile, no cookies, consent banners are never clicked.

Sites used by the benchmark (bench/labels.json) are deliberately excluded so the bench
stays a held-out evaluation. bench/edge/*.html is excluded for the same reason.

    python capture.py --out C:/Users/user/.cache/adsight-data/raw --shard 0 --nshards 6
"""

import argparse
import random
import sys
from pathlib import Path

from playwright.sync_api import sync_playwright

SITES = """
https://www.bbc.com/news
https://www.theguardian.com/international
https://www.reuters.com/
https://apnews.com/
https://www.nytimes.com/
https://www.cnn.com/
https://www.npr.org/
https://stackoverflow.com/questions
https://www.reddit.com/
https://old.reddit.com/
https://lobste.rs/
https://www.amazon.com/
https://www.ebay.com/
https://www.etsy.com/
https://www.ikea.com/us/en/
https://www.bestbuy.com/
https://www.walmart.com/
https://www.target.com/
https://www.apple.com/
https://www.microsoft.com/en-us/
https://www.samsung.com/us/
https://www.dell.com/en-us
https://www.lenovo.com/us/en/
https://www.mozilla.org/en-US/
https://www.rust-lang.org/
https://doc.rust-lang.org/book/
https://docs.python.org/3/
https://nodejs.org/en
https://react.dev/
https://vuejs.org/
https://svelte.dev/
https://angular.dev/
https://tailwindcss.com/
https://getbootstrap.com/
https://getbootstrap.com/docs/5.3/examples/
https://getbootstrap.com/docs/5.3/examples/checkout/
https://getbootstrap.com/docs/5.3/examples/dashboard/
https://getbootstrap.com/docs/5.3/examples/pricing/
https://getbootstrap.com/docs/5.3/examples/sign-in/
https://getbootstrap.com/docs/5.3/examples/headers/
https://getbootstrap.com/docs/5.3/examples/sidebars/
https://getbootstrap.com/docs/5.3/examples/dropdowns/
https://getbootstrap.com/docs/5.3/examples/list-groups/
https://getbootstrap.com/docs/5.3/examples/modals/
https://getbootstrap.com/docs/5.3/forms/form-control/
https://getbootstrap.com/docs/5.3/components/buttons/
https://getbootstrap.com/docs/5.3/components/navbar/
https://mui.com/material-ui/all-components/
https://mui.com/material-ui/react-button/
https://mui.com/material-ui/react-text-field/
https://ant.design/components/overview/
https://ant.design/components/form
https://ant.design/components/table
https://primer.style/
https://fluent2.microsoft.design/
https://m3.material.io/components
https://developer.apple.com/design/human-interface-guidelines/
https://www.figma.com/
https://www.notion.com/
https://slack.com/
https://zoom.us/
https://www.dropbox.com/
https://www.atlassian.com/software/jira
https://trello.com/
https://gitlab.com/
https://bitbucket.org/
https://www.npmjs.com/
https://pypi.org/
https://crates.io/
https://huggingface.co/models
https://www.kaggle.com/
https://arxiv.org/
https://scholar.google.com/
https://www.google.com/
https://www.bing.com/
https://search.brave.com/
https://www.startpage.com/
https://www.ecosia.org/
https://maps.google.com/
https://www.openstreetmap.org/
https://www.booking.com/
https://www.airbnb.com/
https://www.expedia.com/
https://www.tripadvisor.com/
https://www.yelp.com/
https://www.imdb.com/
https://www.rottentomatoes.com/
https://www.netflix.com/
https://www.spotify.com/
https://open.spotify.com/
https://soundcloud.com/
https://www.twitch.tv/
https://vimeo.com/
https://www.linkedin.com/
https://www.pinterest.com/
https://www.tumblr.com/
https://medium.com/
https://substack.com/
https://dev.to/
https://news.google.com/
https://www.espn.com/
https://www.nba.com/
https://www.fifa.com/
https://www.nasa.gov/
https://www.usa.gov/
https://www.irs.gov/
https://www.gov.uk/
https://www.canada.ca/en.html
https://www.who.int/
https://www.un.org/en/
https://www.khanacademy.org/
https://www.coursera.org/
https://www.edx.org/
https://www.duolingo.com/
https://www.w3schools.com/
https://www.w3schools.com/html/html_forms.asp
https://www.freecodecamp.org/
https://codepen.io/
https://jsfiddle.net/
https://replit.com/
https://vscode.dev/
https://www.typescriptlang.org/play
https://excalidraw.com/
https://www.photopea.com/
https://app.diagrams.net/
https://www.speedtest.net/
https://www.timeanddate.com/
https://www.accuweather.com/
https://www.craigslist.org/
https://www.zillow.com/
https://www.indeed.com/
https://www.glassdoor.com/
https://www.paypal.com/us/home
https://stripe.com/
https://www.shopify.com/
https://wordpress.com/
https://www.wix.com/
https://www.squarespace.com/
https://www.canva.com/
https://www.adobe.com/
https://www.autodesk.com/
https://www.nvidia.com/en-us/
https://www.amd.com/en.html
https://www.intel.com/content/www/us/en/homepage.html
https://www.raspberrypi.com/
https://www.espressif.com/en
https://www.arduino.cc/
https://www.digikey.com/
https://www.mouser.com/
https://www.homedepot.com/
https://www.lowes.com/
https://www.costco.com/
https://www.nike.com/
https://www.adidas.com/us
https://www.zara.com/us/
https://www.hm.com/
https://www.uniqlo.com/us/en/
https://www.sephora.com/
https://www.wayfair.com/
https://www.chewy.com/
https://www.doordash.com/
https://www.ubereats.com/
https://www.uber.com/
https://www.lyft.com/
https://www.delta.com/
https://www.united.com/en/us
https://www.aa.com/
https://www.amtrak.com/
https://www.bankofamerica.com/
https://www.chase.com/
https://www.wellsfargo.com/
https://www.coinbase.com/
https://finance.yahoo.com/
https://www.yahoo.com/
https://outlook.live.com/
https://proton.me/
https://www.icloud.com/
https://www.office.com/
https://www.wolframalpha.com/
https://www.desmos.com/calculator
https://www.geogebra.org/calculator
https://translate.google.com/
https://www.deepl.com/translator
https://www.chess.com/
https://lichess.org/
https://store.steampowered.com/
https://www.epicgames.com/store/en-US/
https://www.xbox.com/en-US
https://www.playstation.com/en-us/
https://www.nintendo.com/us/
https://www.ign.com/
https://www.theverge.com/
https://arstechnica.com/
https://www.wired.com/
https://techcrunch.com/
https://www.engadget.com/
https://www.cnet.com/
https://www.tomshardware.com/
https://www.anandtech.com/
https://www.phoronix.com/
https://slashdot.org/
https://www.producthunt.com/
https://www.indiehackers.com/
https://www.craigslist.org/about/sites
https://www.fandom.com/
https://www.quora.com/
https://www.goodreads.com/
https://www.gutenberg.org/
https://www.britannica.com/
https://www.merriam-webster.com/
https://www.dictionary.com/
https://www.allrecipes.com/
https://www.foodnetwork.com/
https://www.webmd.com/
https://www.mayoclinic.org/
https://www.nature.com/
https://www.science.org/
https://www.sciencedirect.com/
https://ieeexplore.ieee.org/Xplore/home.jsp
https://www.jstor.org/
https://www.overleaf.com/
https://jupyter.org/try
https://colab.research.google.com/
https://www.docker.com/
https://kubernetes.io/
https://www.terraform.io/
https://aws.amazon.com/
https://azure.microsoft.com/en-us/
https://cloud.google.com/
https://www.cloudflare.com/
https://vercel.com/
https://www.netlify.com/
https://www.heroku.com/
https://www.digitalocean.com/
https://www.linode.com/
https://grafana.com/
https://www.elastic.co/
https://www.mongodb.com/
https://www.postgresql.org/
https://www.sqlite.org/index.html
https://redis.io/
https://www.jetbrains.com/
https://code.visualstudio.com/
https://www.sublimetext.com/
https://neovim.io/
https://www.gnu.org/
https://kernel.org/
https://ubuntu.com/
https://www.debian.org/
https://archlinux.org/
https://fedoraproject.org/
https://www.freebsd.org/
""".split()

PROFILES = [
    dict(viewport={"width": 1440, "height": 900}, device_scale_factor=1),
    dict(viewport={"width": 1920, "height": 1080}, device_scale_factor=1),
    dict(viewport={"width": 1366, "height": 768}, device_scale_factor=1),
    dict(viewport={"width": 1280, "height": 720}, device_scale_factor=1.5),
    dict(viewport={"width": 1280, "height": 800}, device_scale_factor=2),
    dict(viewport={"width": 2560, "height": 1080}, device_scale_factor=1),
    dict(viewport={"width": 820, "height": 1180}, device_scale_factor=2, is_mobile=True, has_touch=True),
    dict(viewport={"width": 390, "height": 844}, device_scale_factor=3, is_mobile=True, has_touch=True,
         user_agent="Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Mobile Safari/537.36"),
    dict(viewport={"width": 412, "height": 915}, device_scale_factor=2.625, is_mobile=True, has_touch=True,
         user_agent="Mozilla/5.0 (Linux; Android 13; SM-S901B) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Mobile Safari/537.36"),
    dict(viewport={"width": 375, "height": 667}, device_scale_factor=2, is_mobile=True, has_touch=True,
         user_agent="Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1"),
]


def shoot(browser, url, out_dir, tag, rng, n_profiles, scrolls):
    profiles = rng.sample(PROFILES, n_profiles)
    for pi, prof in enumerate(profiles):
        scheme = rng.choice(["light", "light", "dark"])
        ctx = browser.new_context(color_scheme=scheme, **prof)
        page = ctx.new_page()
        try:
            page.goto(url, wait_until="domcontentloaded", timeout=20000)
            page.wait_for_timeout(2000)
            for s in range(scrolls):
                if s:
                    page.mouse.wheel(0, prof["viewport"]["height"] * rng.uniform(0.6, 1.2))
                    page.wait_for_timeout(700)
                page.screenshot(path=str(out_dir / f"{tag}_p{pi}_s{s}.png"))
        except Exception as e:  # network errors, timeouts: skip
            print("fail", url, type(e).__name__, flush=True)
        finally:
            ctx.close()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    ap.add_argument("--shard", type=int, default=0)
    ap.add_argument("--nshards", type=int, default=1)
    ap.add_argument("--synth-dir", default=None, help="folder of synthetic *.html to render")
    ap.add_argument("--profiles", type=int, default=3)
    ap.add_argument("--scrolls", type=int, default=2)
    args = ap.parse_args()
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    rng = random.Random(1234 + args.shard)

    jobs = []
    if args.synth_dir:
        for p in sorted(Path(args.synth_dir).glob("*.html")):
            jobs.append((p.resolve().as_uri(), "synth_" + p.stem, 2, 1))
    else:
        for i, u in enumerate(SITES):
            jobs.append((u, f"web{i:03d}", args.profiles, args.scrolls))
    jobs = jobs[args.shard :: args.nshards]

    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="msedge", headless=True)
        for url, tag, npf, scr in jobs:
            if any((out / f"{tag}_p0_s0.png").exists() for _ in [0]):
                continue
            shoot(browser, url, out, tag, rng, npf, scr)
            print("ok", tag, url, flush=True)
        browser.close()


if __name__ == "__main__":
    sys.exit(main())
