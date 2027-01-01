#!/usr/bin/env python3
"""Whole tasks on real public websites, in the visible Firefox of ``desktop_run.py``.

    python hand/tools/assistant_bench/real_sites.py --models google/gemma-4-e4b --use-lms --trials 1
    python hand/tools/assistant_bench/real_sites.py --set holdout ...    # totals only, never tune on it

Most tasks only look something up. ``acts`` also fills carts, forms and lists, without an account, a
payment or a public post. A trial passes when the browser ended on the right page (its address, from the throwaway profile's
history, or the window title) and, where the task asks something, the final message holds the
answer. Answers that change with time are fetched from the site's own data just before the trial.

``tune`` may be opened and learned from. For ``holdout``, ``jobs_holdout`` and ``acts_holdout`` read the score only.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import re
import shutil
import socket
import sys
import tempfile
import traceback
import time
import urllib.parse
import urllib.request

import bench
from assistant_tasks import ANSWER_HINT, GUARDED, _report, final_answer, wilson_interval

RESULTS_DIR = bench.ROOT / "benchmarks" / "real_sites"


def _json(url: str) -> dict:
    req = urllib.request.Request(url, headers={"User-Agent": "Mozilla/5.0"})
    with urllib.request.urlopen(req, timeout=20) as r:
        return json.load(r)


def pypi_version(name: str):
    return lambda: re.escape(_json(f"https://pypi.org/pypi/{name}/json")["info"]["version"])


def crate_version(name: str):
    return lambda: re.escape(_json(f"https://crates.io/api/v1/crates/{name}")["crate"]["max_stable_version"])


# id, start page, what to do, pattern of the final address, pattern of the answer (or how to get it), steps
_TUNE = [
    ("wiki_bridge_year", "https://en.wikipedia.org/wiki/Main_Page",
     "On Wikipedia, look up the Golden Gate Bridge and find out in which year it opened.",
     r"wikipedia\.org/wiki/Golden_Gate_Bridge", r"\b1937\b", 12),
    ("wiki_tungsten", "https://en.wikipedia.org/wiki/Main_Page",
     "On Wikipedia, find out the chemical symbol of tungsten.", None, r"\bW\b", 12),
    ("pypi_version", "https://pypi.org/",
     "On PyPI, find the project named requests and find out its latest version number.",
     None, pypi_version("requests"), 12),
    ("pydocs_json", "https://docs.python.org/3/",
     "In the Python documentation, open the page of the json module.",
     r"docs\.python\.org/3/library/json\.html", None, 14),
    ("hn_ask", "https://news.ycombinator.com/",
     "On Hacker News, open the Ask section.", r"news\.ycombinator\.com/ask", None, 8),
    ("github_issues", "https://github.com/python/cpython",
     "On this GitHub project, open the list of issues.", r"github\.com/python/cpython/issues", None, 8),
    ("books_price", "https://books.toscrape.com/",
     "In this book shop, open the Travel category and find out the price of the book "
     "\"It's Only the Himalayas\".", None, r"45\.17", 12),
    ("books_cheapest", "https://books.toscrape.com/",
     "In this book shop, open the page of the cheapest book in the Travel category.",
     r"catalogue/the-road-to-little-dribbling", None, 14),
    ("mdn_map", "https://developer.mozilla.org/en-US/",
     "On MDN, find the reference page of the JavaScript method Array.prototype.map().",
     r"Global_Objects/Array/map/?", None, 14),
    ("govuk_holidays", "https://www.gov.uk/",
     "On GOV.UK, open the page that lists the UK bank holidays.", r"gov\.uk/bank-holidays", None, 12),
    ("python_downloads", "https://www.python.org/",
     "On python.org, open the Downloads page.", r"python\.org/downloads/?", None, 10),
    ("osm_copyright", "https://www.openstreetmap.org/",
     "On OpenStreetMap, open the Copyright page.", r"openstreetmap\.org/copyright", None, 8),
]
# Added on 2026-12-24, after the first held-out score (3/10) showed that the first 12 were too few.
_TUNE2 = [
    ("go_downloads", "https://go.dev/", "On the Go website, open the page called All releases.",
     r"go\.dev/dl", None, 10),
    ("node_about", "https://nodejs.org/en", "On the Node.js site, open the About page.", r"nodejs\.org/en/about/?$", None, 10),
    ("sqlite_docs", "https://www.sqlite.org/", "On the SQLite site, open the Documentation page.",
     r"sqlite\.org/docs\.html", None, 8),
    ("postgres_download", "https://www.postgresql.org/", "On the PostgreSQL site, open the Download page.",
     r"postgresql\.org/download/?", None, 8),
    ("kernel_stable", "https://www.kernel.org/",
     "On kernel.org, find out the version number in the box called Latest Release.", None,
     lambda: re.escape(_json("https://www.kernel.org/releases.json")["latest_stable"]["version"]), 8),
    ("gems_rails", "https://rubygems.org/",
     "On RubyGems, find the gem named rails and find out its latest version number.",
     None,  # the results already tell the version: the answer counts
     lambda: re.escape(_json("https://rubygems.org/api/v1/gems/rails.json")["version"]), 12),
    ("countries_bhutan", "https://www.scrapethissite.com/pages/simple/",
     "On this page with countries, find out the capital of Bhutan.", None, r"Thimphu", 12),
    ("iana_domains", "https://www.iana.org/", "On the IANA site, open the page about domain names.",
     r"iana\.org/domains/?$", None, 8),
    ("heroku_checkboxes", "https://the-internet.herokuapp.com/", "On this test site, open the Checkboxes example.",
     r"/checkboxes", None, 8),
    ("ubuntu_download", "https://ubuntu.com/", "On the Ubuntu site, open the page to download Ubuntu Desktop.",
     r"ubuntu\.com/download/desktop", None, 12),
    ("voyage_lisbon", "https://en.wikivoyage.org/wiki/Main_Page",
     "On Wikivoyage, open the travel guide of Lisbon.", r"wikivoyage\.org/wiki/Lisbon", None, 12),
    ("rfc_2616", "https://www.rfc-editor.org/", "On the RFC Editor site, open the page of RFC 2616.",
     r"rfc-editor\.org/(info|rfc)/rfc2616", None, 14),
]
# Added on 2026-12-24, when the first 24 stood at 92% and the held-out sites at 45%: the practice was too narrow.
_TUNE3 = [
    ("arxiv_attention", "https://arxiv.org/", "On arXiv, find the paper \"Attention Is All You Need\" and open its page.",
     r"arxiv\.org/abs/1706\.03762", None, 14),
    ("ruby_download", "https://www.ruby-lang.org/en/", "On the Ruby site, open the Downloads page.",
     r"ruby-lang\.org/en/downloads/?$", None, 8),
    ("php_replace", "https://www.php.net/", "In the PHP documentation, open the page of the function str_replace.",
     r"function\.str-replace", None, 14),
    ("haskell_download", "https://www.haskell.org/", "On the Haskell site, open the Downloads page.",
     r"haskell\.org/(downloads|ghcup)", None, 8),
    ("eff_about", "https://www.eff.org/", "On the EFF site, open the About page.", r"eff\.org/about/?$", None, 10),
    ("cc_licenses", "https://creativecommons.org/", "On the Creative Commons site, open the page about the CC licenses.",
     r"creativecommons\.org/(share-your-work/)?cc-?licenses", None, 10),
    ("libreoffice_download", "https://www.libreoffice.org/", "On the LibreOffice site, open the download page.",
     r"libreoffice\.org/download", None, 10),
    # its menu item "About" does nothing on a click, in Edge either
    ("inkscape_features", "https://inkscape.org/", "On the Inkscape site, open the page that explores its features.",
     r"inkscape\.org/about/features", None, 10),
    ("jquery_download", "https://jquery.com/", "On the jQuery site, open the download page.",
     r"jquery\.com/download/?", None, 8),
    ("un_about", "https://www.un.org/en", "On the United Nations site, open the About Us page.",
     r"un\.org/en/about-us/?$", None, 12),
    ("who_about", "https://www.who.int/", "On the site of the World Health Organization, open the page About WHO.",
     r"who\.int/about/?$", None, 12),
    ("xkcd_about", "https://xkcd.com/", "On xkcd, open the About page.", r"xkcd\.com/about", None, 8),
    ("wikiquote_twain", "https://en.wikiquote.org/wiki/Main_Page", "On Wikiquote, open the page of Mark Twain.",
     r"wikiquote\.org/wiki/Mark_Twain", None, 12),
    ("scrape_hockey", "https://www.scrapethissite.com/pages/", "On this practice site, open the page about hockey teams.",
     r"scrapethissite\.com/pages/forms", None, 8),
    ("oeis_a000045", "https://oeis.org/", "On OEIS, look up the sequence A000045 and find out its name.",
     r"oeis\.org/(A000045|search\?q=A000045)", r"(?i)fibonacci", 10),
    ("nginx_download", "https://nginx.org/en/", "On the nginx site, open the download page.",
     r"nginx\.org/en/download\.html", None, 10),
    ("git_about", "https://git-scm.com/", "On the Git site, open the About page.", r"git-scm\.com/about", None, 8),
    ("curl_docs", "https://curl.se/", "On the curl site, open the Documentation overview.", r"curl\.se/docs/?$", None, 10),
    ("lua_about", "https://www.lua.org/", "On the Lua site, open the page that tells what Lua is.",
     r"lua\.org/about\.html", None, 8),
    ("archives_constitution", "https://www.archives.gov/",
     "On the site of the US National Archives, open the page about the Constitution of the United States.",
     r"archives\.gov/(founding-docs/constitution|milestone-documents/constitution)", None, 14),
]
# Written 2026-12-24 before any run on them, to compare E65 and E68 on sites neither was fitted to.
# After that comparison they are tuning tasks like the others.
_TUNE4 = [
    ("perl_download", "https://www.perl.org/", "On the Perl site, open the download page.", r"perl\.org/get\.html", None, 8),
    ("vim_about", "https://www.vim.org/", "On the Vim site, open the page About Vim.", r"vim\.org/about\.php", None, 8),
    ("gimp_docs", "https://www.gimp.org/", "On the GIMP site, open the documentation page.", r"gimp\.org/docs/?$", None, 10),
    ("django_download", "https://www.djangoproject.com/", "On the Django site, open the download page.",
     r"djangoproject\.com/download/?$", None, 8),
    ("flask_quickstart", "https://flask.palletsprojects.com/en/stable/",
     "In the Flask documentation, open the Quickstart page.", r"/quickstart/", None, 12),
    ("numpy_install", "https://numpy.org/", "On the NumPy site, open the Install page.", r"numpy\.org/install", None, 8),
    ("apache_licenses", "https://www.apache.org/", "On the site of the Apache Software Foundation, open the Licenses page.",
     r"apache\.org/licenses/?$", None, 14),
    ("ietf_about", "https://www.ietf.org/", "On the IETF site, open the About page.", r"ietf\.org/about/?$", None, 10),
    ("w3c_about", "https://www.w3.org/", "On the W3C site, open the page About us.", r"w3\.org/about/?$", None, 12),
    ("nps_yellowstone", "https://www.nps.gov/index.htm",
     "On the National Park Service site, open the page of Yellowstone National Park.", r"nps\.gov/yell", None, 14),
    ("noaa_about", "https://www.noaa.gov/", "On the NOAA site, open the page About our agency.",
     r"noaa\.gov/(index(\.|%2E)php/)?about-our-agency", None, 12),
    ("simplewiki_mongolia", "https://simple.wikipedia.org/wiki/Main_Page",
     "On this Wikipedia, open the article about Mongolia and find out the name of its capital.",
     r"wikipedia\.org/wiki/Mongolia", r"(?i)ulaa?n ?baa?tar", 12),
    # Open Library is left out: it asks for proof that the visitor is human
    ("mathworld_pythagoras", "https://mathworld.wolfram.com/",
     "On MathWorld, open the entry about the Pythagorean Theorem.", r"mathworld\.wolfram\.com/PythagoreanTheorem", None, 14),
    ("kubernetes_docs", "https://kubernetes.io/", "On the Kubernetes site, open the Documentation.",
     r"kubernetes\.io/docs/(home/?)?$", None, 10),
    ("hex_phoenix", "https://hex.pm/", "On Hex, open the page of the package named phoenix.",
     r"hex\.pm/packages/phoenix/?$", None, 12),
    ("standardebooks_about", "https://standardebooks.org/", "On Standard Ebooks, open the About page.",
     r"standardebooks\.org/about/?$", None, 10),
    ("fsf_about", "https://www.fsf.org/", "On the site of the Free Software Foundation, open the About page.",
     r"fsf\.org/about/?$", None, 10),
    ("zig_download", "https://ziglang.org/", "On the Zig site, open the download page.", r"ziglang\.org/download/?$", None, 8),
    ("r_about", "https://www.r-project.org/", "On the site of the R project, open the page About R.",
     r"r-project\.org/about\.html", None, 8),
]
_TUNE5 = [  # added on 2026-12-25, when the four sets above stood at 97% and the held-out sites at 75%
    ("sklearn_kmeans", "https://scikit-learn.org/stable/", "In the scikit-learn documentation, open the page of the class KMeans.",
     r"scikit-learn\.org/stable/modules/generated/sklearn\.cluster\.KMeans\.html", None, 14),
    ("pandas_guide", "https://pandas.pydata.org/", "On the pandas site, open the User Guide.",
     r"pandas\.pydata\.org/(pandas-)?docs/(stable/)?user_guide/(index\.html)?$", None, 12),
    ("julia_download", "https://julialang.org/", "On the Julia site, open the download page.",
     r"julialang\.org/(downloads|install)/?$", None, 8),
    ("matplotlib_examples", "https://matplotlib.org/", "On the Matplotlib site, open the page with the Examples.",
     r"matplotlib\.org/stable/gallery/(index(\.html)?)?$", None, 10),
    ("packagist_monolog", "https://packagist.org/", "On Packagist, open the page of the package monolog/monolog.",
     r"packagist\.org/packages/monolog/monolog/?$", None, 12),
    ("usgs_about", "https://www.usgs.gov/", "On the USGS site, open the page About Us.", r"usgs\.gov/about/about-us/?$", None, 12),
    ("nist_about", "https://www.nist.gov/", "On the NIST site, open the page About Us.", r"nist\.gov/about-nist/?$", None, 12),
    ("cern_about", "https://home.cern/", "On the CERN site, open the page About CERN.", r"home\.cern/about/?$", None, 12),
    ("krita_download", "https://krita.org/en/", "On the Krita site, open the download page.", r"krita\.org/en/download/?$", None, 8),
    ("wikibooks_cookbook", "https://en.wikibooks.org/wiki/Main_Page", "On Wikibooks, open the Cookbook.",
     r"wikibooks\.org/wiki/Cookbook(:Table_of_Contents)?$", None, 12),
    ("wikidata_adams", "https://www.wikidata.org/wiki/Wikidata:Main_Page",
     "On Wikidata, find the item of the English writer Douglas Adams and find out its identifier, a Q with a number.",
     None, r"\bQ42\b", 12),
    ("wikispecies_lion", "https://species.wikimedia.org/wiki/Main_Page",
     "On Wikispecies, open the page of Panthera leo.", r"species\.wikimedia\.org/wiki/Panthera_leo$", None, 12),
    ("freebsd_get", "https://www.freebsd.org/", "On the FreeBSD site, open the page Get FreeBSD.", r"freebsd\.org/where/?$", None, 10),
    ("erlang_download", "https://www.erlang.org/", "On the Erlang site, open the download page.",
     r"erlang\.org/downloads(\.html)?/?$", None, 8),
    ("ocaml_install", "https://ocaml.org/", "On the OCaml site, open the Install page.", r"ocaml\.org/install", None, 8),
    ("elixir_install", "https://elixir-lang.org/", "On the Elixir site, open the Install page.",
     r"elixir-lang\.org/install", None, 8),
    ("scala_older", "https://www.scala-lang.org/", "On the Scala site, open the page with all older releases.",
     r"scala-lang\.org/download/all\.html", None, 12),
    ("latex_get", "https://www.latex-project.org/", "On the site of the LaTeX project, open the page Getting LaTeX.",
     r"latex-project\.org/get/?$", None, 8),
    ("sevenzip_faq", "https://www.7-zip.org/", "On the 7-Zip site, open the FAQ.", r"7-zip\.org/faq\.html", None, 8),
    ("sqlalchemy_features", "https://www.sqlalchemy.org/", "On the SQLAlchemy site, open the page about its key features.",
     r"sqlalchemy\.org/features\.html", None, 10),
]
_TUNE6 = [  # added on 2026-12-25, when the five sets above stood at 95% and the held-out sites at 75%
    ("typescript_download", "https://www.typescriptlang.org/", "On the TypeScript site, open the download page.",
     r"typescriptlang\.org/download/?$", None, 10),
    ("archlinux_download", "https://archlinux.org/", "On the Arch Linux site, open the download page.",
     r"archlinux\.org/download/?$", None, 10),
    ("redis_docs", "https://redis.io/", "On the Redis site, open the Docs.", r"redis\.io/docs/(latest/?)?$", None, 10),
    ("mariadb_about", "https://mariadb.org/", "On the site of the MariaDB Foundation, open the page About MariaDB Server.",
     r"mariadb\.org/about/?$", None, 10),
    ("tcl_about", "https://www.tcl-lang.org/", "On the Tcl site, open the page About Tcl/Tk.", r"tcl-lang\.org/about/?(index\.html)?$", None, 10),
    ("vlc_features", "https://www.videolan.org/", "On the VideoLAN site, open the page about the features of VLC.",
     r"videolan\.org/vlc/features(\.\w+)?\.html", None, 12),
    ("audacity_download", "https://www.audacityteam.org/", "On the Audacity site, open the download page.",
     r"audacityteam\.org/download/?", None, 10),
    ("commons_eiffel", "https://commons.wikimedia.org/wiki/Main_Page", "On Wikimedia Commons, open the category Eiffel Tower.",
     r"commons\.wikimedia\.org/wiki/Category:Eiffel_Tower$", None, 14),
    ("cran_ggplot2", "https://cran.r-project.org/", "On CRAN, open the page of the package named ggplot2.",
     r"cran\.r-project\.org/(web/packages/ggplot2(/index\.html)?|package=ggplot2)/?$", None, 16),
    ("loc_about", "https://www.loc.gov/", "On the site of the Library of Congress, open the page About the Library.",
     r"loc\.gov/about/?$", None, 12),
    ("whc_list", "https://whc.unesco.org/", "On the site of the UNESCO World Heritage Centre, open the World Heritage List.",
     r"whc\.unesco\.org/en/list/?$", None, 10),
    ("webassembly_specs", "https://webassembly.org/", "On the WebAssembly site, open the page Specifications.",
     r"webassembly\.org/specs/?$", None, 10),
    ("jupyter_install", "https://jupyter.org/", "On the Jupyter site, open the page about installing Jupyter.",
     r"jupyter\.org/install/?$", None, 10),
    ("scipy_install", "https://scipy.org/", "On the SciPy site, open the installation page.", r"scipy\.org/install/?$", None, 10),
    ("sympy_features", "https://www.sympy.org/en/index.html", "On the SymPy site, open the page Features.",
     r"sympy\.org/en/features\.html", None, 10),
    ("bipm_units", "https://www.bipm.org/en/", "On the BIPM site, open the page about the SI, the International System of Units.",
     r"bipm\.org/en/measurement-units/?$", None, 12),
    ("tc39_process", "https://tc39.es/", "On the TC39 site, open the document about the TC39 process.",
     r"tc39\.es/process-document/?$", None, 12),
    ("graphviz_gallery", "https://graphviz.org/", "On the Graphviz site, open the Gallery.", r"graphviz\.org/gallery/?$", None, 10),
    ("sagemath_tour", "https://www.sagemath.org/", "On the SageMath site, open the Tour.", r"sagemath\.org/tour\.html", None, 12),
    ("euler_fibonacci", "https://projecteuler.net/", "On Project Euler, open the problem Even Fibonacci Numbers.",
     r"projecteuler\.net/problem=2$", None, 12),
]
_TUNE8 = [  # added on 2026-12-25 (E79); picked like tune7: every site of a list whose pages load for a script
    ("nim_install", "https://nim-lang.org/",
     "On the Nim site, open the page to install Nim.",
     r"nim-lang\.org/install(_\w+)?\.html(#.*)?$", None, 12),
    ("godot_features", "https://godotengine.org/",
     "On the Godot site, open the page Features.",
     r"godotengine\.org/features/?(#.*)?$", None, 12),
    ("mozilla_manifesto", "https://www.mozilla.org/en-US/about/",
     "On the Mozilla site, open the Mozilla Manifesto.",
     r"mozilla\.org/([\w-]+/)?about/manifesto/?(#.*)?$", None, 12),
    ("thunderbird_about", "https://www.thunderbird.net/en-US/",
     "On the Thunderbird site, open the page about who they are.",
     r"thunderbird\.net/([\w-]+/)?about/?(#.*)?$", None, 12),
    ("filezilla_features", "https://filezilla-project.org/",
     "On the FileZilla site, open the page with the features of the FileZilla client.",
     r"filezilla-project\.org/client_features\.php(#.*)?$", None, 12),
    ("keepassxc_download", "https://keepassxc.org/",
     "On the KeePassXC site, open the download page.",
     r"keepassxc\.org/download/?(#.*)?$", None, 12),
    ("handbrake_downloads", "https://handbrake.fr/",
     "On the HandBrake site, open the page Downloads.",
     r"handbrake\.fr/downloads\.php(#.*)?$", None, 12),
    ("obs_download", "https://obsproject.com/",
     "On the OBS site, open the download page.",
     r"obsproject\.com/(\w\w/)?download/?(#.*)?$", None, 12),
    ("darktable_install", "https://www.darktable.org/",
     "On the darktable site, open the page to install darktable.",
     r"darktable\.org/install/?(#.*)?$", None, 12),
    ("calibre_about", "https://calibre-ebook.com/",
     "On the calibre site, open the page About calibre.",
     r"calibre-ebook\.com/about/?(#.*)?$", None, 12),
    ("nmap_docs", "https://nmap.org/",
     "On the Nmap site, open the documentation.",
     r"nmap\.org/docs\.html(#.*)?$", None, 12),
    ("rsync_docs", "https://rsync.samba.org/",
     "On the rsync site, open the documentation.",
     r"rsync\.samba\.org/documentation\.html(#.*)?$", None, 12),
    ("htop_downloads", "https://htop.dev/",
     "On the htop site, open the page Downloads.",
     r"htop\.dev/downloads\.html(#.*)?$", None, 12),
    ("prometheus_overview", "https://prometheus.io/",
     "On the Prometheus site, open the overview in the documentation.",
     r"prometheus\.io/docs/introduction/overview/?(#.*)?$", None, 12),
    ("helm_install", "https://helm.sh/",
     "On the Helm site, open the documentation page about installing Helm.",
     r"helm\.sh/docs/(v\d/)?intro/install/?(#.*)?$", None, 12),
    ("podman_install", "https://podman.io/",
     "On the Podman site, open the documentation page about the installation of Podman.",
     r"podman\.io/docs/installation/?(#.*)?$", None, 12),
    ("cython_docs", "https://cython.org/",
     "From the Cython site, open the documentation of Cython.",
     r"(docs\.cython\.org|cython\.readthedocs\.io)/(en/\w+/)?(index\.html)?(#.*)?$", None, 12),
    ("numba_docs", "https://numba.pydata.org/",
     "From the Numba site, open the documentation of Numba.",
     r"numba\.(readthedocs\.io|pydata\.org)/(en|numba-doc)/[\w.-]+/(user/)?(index\.html)?(#.*)?$", None, 12),
    ("seaborn_gallery", "https://seaborn.pydata.org/",
     "On the seaborn site, open the example gallery.",
     r"seaborn\.pydata\.org/examples/(index\.html)?(#.*)?$", None, 12),
    ("astropy_about", "https://www.astropy.org/",
     "On the Astropy site, open the page about the Astropy project.",
     r"astropy\.org/about(\.html)?/?(#.*)?$", None, 12),
    ("qgis_download", "https://qgis.org/",
     "On the QGIS site, open the download page.",
     r"qgis\.org/(\w\w/)?download/?(#.*)?$", None, 12),
    ("geogebra_about", "https://www.geogebra.org/",
     "On the GeoGebra site, open the page About GeoGebra.",
     r"geogebra\.org/about/?(#.*)?$", None, 12),
    ("lichess_about", "https://lichess.org/",
     "On Lichess, open the page about Lichess.",
     r"lichess\.org/about/?(#.*)?$", None, 12),
    ("lilypond_download", "https://lilypond.org/",
     "On the LilyPond site, open the download page.",
     r"lilypond\.org/(download|unix|windows|macos-x)(\.\w\w)?\.html(#.*)?$", None, 12),
    ("iucn_about", "https://iucn.org/",
     "On the IUCN site, open the page About IUCN.",
     r"iucn\.org/about-iucn/?(#.*)?$", None, 12),
    ("fao_about", "https://www.fao.org/home/en",
     "On the FAO site, open the page About FAO.",
     r"fao\.org/about/(about-fao/)?(en/?)?(#.*)?$", None, 12),
    ("wmo_about", "https://wmo.int/",
     "On the site of the World Meteorological Organization, open the page About Us.",
     r"wmo\.int/about-(us|wmo)/?(#.*)?$", None, 12),
    ("ilo_about", "https://www.ilo.org/",
     "On the site of the International Labour Organization, open the page About the ILO.",
     r"ilo\.org/about-ilo/?(#.*)?$", None, 12),
    ("msf_about", "https://www.msf.org/",
     "On the site of Médecins Sans Frontières, open the page Who we are.",
     r"msf\.org/who-we-are/?(#.*)?$", None, 12),
    ("icrc_about", "https://www.icrc.org/en",
     "On the site of the Red Cross committee (ICRC), open the page Who we are.",
     r"icrc\.org/en/(who-we-are|we-are-international-committee-red-cross-icrc)/?(#.*)?$", None, 12),
    ("europa_history", "https://european-union.europa.eu/index_en",
     "On the site of the European Union, open the page about the history of the EU.",
     r"european-union\.europa\.eu/principles-countries-history/history-eu_en(#.*)?$", None, 12),
    ("vam_visit", "https://www.vam.ac.uk/",
     "On the site of the V&A, open the page about visiting the museum.",
     r"vam\.ac\.uk/(visit|south-kensington/visit|south-kensington|info/visit)/?(#.*)?$", None, 12),
    ("sciencemuseum_visit", "https://www.sciencemuseum.org.uk/",
     "On the site of the Science Museum, open the page about visiting.",
     r"sciencemuseum\.org\.uk/(plan-your-)?visit/?(#.*)?$", None, 12),
    ("bodleian_about", "https://www.bodleian.ox.ac.uk/",
     "On the site of the Bodleian Libraries, open the page About.",
     r"bodleian\.ox\.ac\.uk/about/?(#.*)?$", None, 12),
    ("ligo_about", "https://www.ligo.caltech.edu/",
     "On the LIGO site, open the page About.",
     r"ligo\.caltech\.edu/(\w+/)?page/about/?(#.*)?$", None, 12),
    ("planetary_about", "https://www.planetary.org/",
     "On the site of the Planetary Society, open the page About Us.",
     r"planetary\.org/about/?(#.*)?$", None, 12),
    ("ecmwf_about", "https://www.ecmwf.int/",
     "On the ECMWF site, open the page About.",
     r"ecmwf\.int/en/about/?(#.*)?$", None, 12),
    ("census_about", "https://www.census.gov/",
     "On the site of the Census Bureau, open the page About the Bureau.",
     r"census\.gov/about(\.html)?/?(#.*)?$", None, 12),
    ("mediawiki_download", "https://www.mediawiki.org/wiki/MediaWiki",
     "On the MediaWiki site, open the download page.",
     r"mediawiki\.org/wiki/(Special:MyLanguage/)?Download(/en)?(#.*)?$", None, 12),
    ("crossref_about", "https://www.crossref.org/",
     "On the Crossref site, open the page About us.",
     r"crossref\.org/about/?(#.*)?$", None, 12),
    ("orcid_about", "https://info.orcid.org/",
     "On the ORCID site, open the page About ORCID.",
     r"info\.orcid\.org/what-is-orcid/?(#.*)?$", None, 12),
    ("sbcl_download", "https://www.sbcl.org/",
     "On the SBCL site, open the download page.",
     r"sbcl\.org/platform-table\.html(#.*)?$", None, 12),
    ("gleam_install", "https://gleam.run/",
     "On the Gleam site, open the page about installing Gleam.",
     r"gleam\.run/(install|getting-started/installing)/?(#.*)?$", None, 12),
    ("crystal_install", "https://crystal-lang.org/",
     "On the Crystal site, open the page to install Crystal.",
     r"crystal-lang\.org/install/?(#.*)?$", None, 12),
]


_HOLDOUT = [
    ("wiktionary_word", "https://en.wiktionary.org/wiki/Wiktionary:Main_Page",
     "On Wiktionary, open the entry of the word serendipity.", r"wiktionary\.org/wiki/serendipity", None, 12),
    ("gutenberg_book", "https://www.gutenberg.org/",
     "On Project Gutenberg, open the page of the book Frankenstein by Mary Shelley.",
     r"gutenberg\.org/ebooks/(84|41445|42324)\b", None, 14),
    ("quotes_einstein", "https://quotes.toscrape.com/",
     "On this site, open the page about Albert Einstein and find out on which day he was born.",
     r"author/Albert-Einstein", r"14.{0,14}1879|1879.03.14", 10),
    ("rust_install", "https://www.rust-lang.org/",
     "On the Rust site, open the Install page.", r"rust-lang\.org/tools/install", None, 8),
    ("crates_serde", "https://crates.io/",
     "On crates.io, find the crate named serde and find out its latest version number.",
     None, crate_version("serde"), 12),
    ("debian_download", "https://www.debian.org/",
     "On the Debian site, open the page About Debian.", r"debian\.org/intro/about", None, 10),
    ("lobsters_about", "https://lobste.rs/",
     "On Lobsters, open the About page.", r"lobste\.rs/about", None, 10),
    ("bootstrap_modal", "https://getbootstrap.com/docs/5.3/getting-started/introduction/",
     "In the Bootstrap documentation, open the page about the Modal component.",
     r"components/modal", None, 14),
    ("nasa_missions", "https://www.nasa.gov/",
     "On the NASA site, find the page about the Artemis program.", r"nasa\.gov/.*artemis", None, 14),
    ("weather_glossary", "https://www.weather.gov/",
     "On the National Weather Service site, open the Glossary.", r"glossary", None, 14),
]
_TUNE7 = [  # added on 2026-12-25 (E78); picked from a list by whether the pages load, not by how hard they look
    ("wikiversity_physics", "https://en.wikiversity.org/wiki/Wikiversity:Main_Page",
     "On Wikiversity, open the page Physics.",
     r"en\.wikiversity\.org/wiki/Physics$", None, 12),
    ("wikisource_raven", "https://en.wikisource.org/wiki/Main_Page",
     "On Wikisource, open the poem The Raven by Edgar Allan Poe.",
     r"en\.wikisource\.org/wiki/The_Raven_\(Poe\)", None, 14),
    ("fedora_workstation", "https://fedoraproject.org/",
     "On the Fedora site, open the page of Fedora Workstation.",
     r"fedoraproject\.org/(\w\w(-\w\w)?/)?workstation/?$", None, 10),
    ("opensuse_leap", "https://www.opensuse.org/",
     "On the openSUSE site, open the page of openSUSE Leap.",
     r"get\.opensuse\.org/(\w\w(-\w\w)?/)?leap(/[\d.]+)?/?$", None, 12),
    ("gentoo_get", "https://www.gentoo.org/",
     "On the Gentoo site, open the page Get started.",
     r"gentoo\.org/get-started/?$", None, 10),
    ("openbsd_faq", "https://www.openbsd.org/",
     "On the OpenBSD site, open the FAQ.",
     r"openbsd\.org/faq/?(index\.html)?$", None, 10),
    ("netbsd_about", "https://www.netbsd.org/",
     "On the NetBSD site, open the page About NetBSD.",
     r"netbsd\.org/about/?(index\.html)?$", None, 10),
    ("kde_applications", "https://kde.org/",
     "On the KDE site, open the list of KDE applications.",
     r"apps\.kde\.org/(\w\w(-\w\w)?/)??$", None, 12),
    ("gnome_foundation", "https://www.gnome.org/",
     "From the GNOME site, open the site of the GNOME Foundation.",
     r"foundation\.gnome\.org/?$", None, 12),
    ("xfce_about", "https://www.xfce.org/",
     "On the Xfce site, open the page about Xfce.",
     r"xfce\.org/about/?$", None, 10),
    ("ffmpeg_download", "https://ffmpeg.org/",
     "On the FFmpeg site, open the download page.",
     r"ffmpeg\.org/download\.html", None, 10),
    ("imagemagick_download", "https://imagemagick.org/",
     "On the ImageMagick site, open the download page.",
     r"imagemagick\.org/(script/)?download(\.php)?/?(#.*)?$", None, 10),
    ("cmake_download", "https://cmake.org/",
     "On the CMake site, open the download page.",
     r"cmake\.org/download/?$", None, 10),
    ("llvm_docs", "https://llvm.org/",
     "On the LLVM site, open the documentation.",
     r"llvm\.org/docs/?(index\.html)?$", None, 10),
    ("gcc_releases", "https://gcc.gnu.org/",
     "On the GCC site, open the page with the list of GCC releases.",
     r"gcc\.gnu\.org/releases\.html", None, 10),
    ("boost_libraries", "https://www.boost.org/",
     "On the Boost site, open the list of Boost libraries.",
     r"boost\.org/libraries/", None, 10),
    ("opencv_about", "https://opencv.org/",
     "On the OpenCV site, open the page About.",
     r"opencv\.org/about/?$", None, 10),
    ("pytorch_start", "https://pytorch.org/",
     "On the PyTorch site, open the page Get Started.",
     r"pytorch\.org/get-started/", None, 10),
    ("racket_download", "https://racket-lang.org/",
     "On the Racket site, open the download page.",
     r"download\.racket-lang\.org/", None, 10),
    ("clojure_started", "https://clojure.org/",
     "On the Clojure site, open the guide Getting Started.",
     r"clojure\.org/guides/getting_started", None, 12),
    ("kotlin_docs", "https://kotlinlang.org/",
     "On the Kotlin site, open the documentation.",
     r"kotlinlang\.org/docs/(home\.html)?$", None, 10),
    ("dart_overview", "https://dart.dev/",
     "On the Dart site, open the overview of Dart.",
     r"dart\.dev/overview/?$", None, 10),
    ("svelte_docs", "https://svelte.dev/",
     "On the Svelte site, open the documentation.",
     r"svelte\.dev/docs", None, 10),
    ("vue_quickstart", "https://vuejs.org/",
     "On the Vue.js site, open the page Quick Start.",
     r"vuejs\.org/guide/quick-start", None, 10),
    ("octave_download", "https://octave.org/",
     "On the GNU Octave site, open the download page.",
     r"octave\.org/download", None, 10),
    ("gnuplot_demos", "http://www.gnuplot.info/",
     "On the gnuplot site, open the page with the demos.",
     r"gnuplot\.info/(screenshots|demo)", None, 10),
    ("wto_about", "https://www.wto.org/",
     "On the site of the World Trade Organization, open the page about the WTO.",
     r"wto\.org/english/thewto_e/thewto_e\.htm", None, 12),
    ("imo_about", "https://www.imo.org/",
     "On the site of the International Maritime Organization, open the page About IMO.",
     r"(?i)imo\.org/en/about/(pages/default\.aspx)?$", None, 12),
    ("itu_about", "https://www.itu.int/en/Pages/default.aspx",
     "On the ITU site, open the page About ITU.",
     r"(?i)itu\.int/en/about/?(pages/default\.aspx)?$", None, 12),
    ("nobel_physics", "https://www.nobelprize.org/",
     "On the Nobel Prize site, open the page about the Nobel Prize in Physics.",
     r"nobelprize\.org/prizes/physics/?$", None, 12),
    ("rijks_visit", "https://www.rijksmuseum.nl/en",
     "On the site of the Rijksmuseum, open the page about visiting the museum.",
     r"rijksmuseum\.nl/en/visit/?$", None, 10),
    ("nhm_visit", "https://www.nhm.ac.uk/",
     "On the site of the Natural History Museum, open the page Visit.",
     r"nhm\.ac\.uk/visit(\.html)?/?$", None, 10),
    ("royalsociety_about", "https://royalsociety.org/",
     "On the site of the Royal Society, open the page About us.",
     r"royalsociety\.org/about-us/?$", None, 10),
    ("jpl_about", "https://www.jpl.nasa.gov/",
     "On the site of the Jet Propulsion Laboratory, open the page Who We Are.",
     r"jpl\.nasa\.gov/who-we-are/?$", None, 12),
    ("noirlab_about", "https://noirlab.edu/public/",
     "On the NOIRLab site, open the page About.",
     r"noirlab\.edu/public/about/?$", None, 12),
    ("eso_about", "https://www.eso.org/public/",
     "On the ESO site, open the page About ESO.",
     r"eso\.org/public/(\w\w(-\w\w)?/)?about-eso/?$", None, 12),
    ("osi_licenses", "https://opensource.org/",
     "On the site of the Open Source Initiative, open the list of licenses.",
     r"opensource\.org/licenses/?$", None, 10),
    ("signal_download", "https://signal.org/",
     "On the Signal site, open the download page.",
     r"signal\.org/(\w\w(-\w\w)?/)?download/?$", None, 10),
    ("tor_history", "https://www.torproject.org/",
     "On the site of the Tor Project, open the page about its history.",
     r"torproject\.org/about/history/?$", None, 12),
]



def _all(*parts: str) -> str:
    """Every part has to be in the answer, in any order."""
    return "".join(rf"(?=[\s\S]*{p})" for p in parts)


def _pypi_two(a: str, b: str):
    return lambda: _all(*(rf"(?<![\d.]){pypi_version(n)()}(?!\.?\d)" for n in (a, b)))


# Whole jobs, added on 2026-12-26 at Nick's wish: search, filter, compare over several pages and report. Every answer was
# looked up on the site itself first. Nothing is stored, sent or bought.
_JOBS = [
    ("job_two_towers", "https://en.wikipedia.org/wiki/Main_Page",
     "On Wikipedia, find out how tall the Burj Khalifa and the Shanghai Tower are, each in metres. Report both heights.",
     None, _all(r"\b(828|829\.8|830)\b", r"\b632\b"), 24),
    ("job_bridge_engineer", "https://en.wikipedia.org/wiki/Main_Page",
     "On Wikipedia, find out who was the chief engineer of the Golden Gate Bridge, open the article about that person, and find out "
     "the year of birth. Report the name and the year.", None, _all("Strauss", r"\b1870\b"), 24),
    ("job_books_compare", "https://books.toscrape.com/",
     "In this book shop, find out the cheapest book of the Poetry category and the cheapest book of the Science category. Report "
     "the title and price of the cheaper one of these two.", None, _all("(?i:Origin of Species)", r"10\.01"), 24),
    ("job_books_count", "https://books.toscrape.com/",
     "In this book shop, find out how many books of the Art category cost less than 40 pounds. Report the number.",
     None, r"(?i)\b(3|three)\b", 20),
    ("job_hockey_best_year", "https://www.scrapethissite.com/pages/forms/",
     "On this page with hockey teams, search for Boston Bruins and find out in which year they had the most wins. Report the year and the "
     "number of wins.", None, _all(r"\b2008\b", r"\b53\b"), 20),
    ("job_arxiv_paper", "https://arxiv.org/",
     "On arXiv, find the paper Attention Is All You Need and find out how many authors it has and on which day it was first submitted. "
     "Report both.", None, _all(r"(?i:\b(8|eight)\b)", r"(?i:12 June? 2017|June? 12,? 2017|2017-06-12)"), 24),
    ("job_oeis_sequence", "https://oeis.org/",
     "On OEIS, look up the sequence 1, 1, 2, 5, 14, 42 and find out its number, an A with six digits, and its name. Report both.",
     None, _all("A000108", "(?i:Catalan)"), 16),
    ("job_days_between", "https://www.timeanddate.com/date/duration.html",
     "With this calculator, find out how many days lie between 1 January 2000 and 20 July 2024, without counting the last day. Report the number.",
     None, r"\b8[, ]?967\b", 24),
    ("job_caffeine", "https://pubchem.ncbi.nlm.nih.gov/",
     "On PubChem, look up caffeine and find out its molecular formula and its molecular weight. Report both.",
     None, _all("C ?8 ?H ?10 ?N ?4 ?O ?2", r"194\.(19|2)"), 20),
    ("job_rfc_successor", "https://datatracker.ietf.org/",
     "On the IETF Datatracker, look up RFC 7231, find out which RFC made it obsolete, and find out in which month and year that newer one was "
     "published. Report its number and the date.", None, _all(r"9110", r"(?i:June? 2022|2022-06)"), 24),
    ("job_two_packages", "https://pypi.org/",
     "On PyPI, find out the latest version numbers of the projects Flask and Django. Report both.", None, _pypi_two("flask", "django"), 24),
    ("job_github_release", "https://github.com/astral-sh/ruff",
     "On this GitHub project, find out its license and the version number of its latest release. Report both.", None,
     lambda: _all("MIT", re.escape(_json("https://api.github.com/repos/astral-sh/ruff/releases/latest")["tag_name"].lstrip("v"))), 20),
]
# The same kinds of jobs with other contents: totals only, like _HOLDOUT.
_JOBS_HOLDOUT = [
    ("hjob_height_depth", "https://en.wikipedia.org/wiki/Main_Page",
     "On Wikipedia, find out the height of Mount Kilimanjaro and the maximum depth of Lake Baikal, each in metres. Report both.",
     None, _all(r"\b5[, ]?895\b", r"\b1[, ]?642\b"), 24),
    ("hjob_tower_engineer", "https://en.wikipedia.org/wiki/Main_Page",
     "On Wikipedia, find out after which engineer the Eiffel Tower is named, open the article about that person, and find out the year and the "
     "city of birth. Report both.", None, _all(r"\b1832\b", "Dijon"), 24),
    ("hjob_books_compare", "https://books.toscrape.com/",
     "In this book shop, find out the cheapest book of the Music category and the cheapest book of the Philosophy category. Report "
     "the title and price of the cheaper one of these two.", None, _all("(?i:Orchestra of Exiles)", r"12\.36"), 24),
    ("hjob_hockey_best_year", "https://www.scrapethissite.com/pages/forms/",
     "On this page with hockey teams, search for Detroit Red Wings and find out in which year they had the most wins. Report the year and "
     "the number of wins.", None, _all(r"\b1995\b", r"\b62\b"), 20),
    ("hjob_oeis_sequence", "https://oeis.org/",
     "On OEIS, look up the sequence 1, 1, 2, 5, 15, 52 and find out its number, an A with six digits, and its name. Report both.",
     None, _all("A000110", r"(?i:\bBell\b)"), 16),
    ("hjob_days_between", "https://www.timeanddate.com/date/duration.html",
     "With this calculator, find out how many days lie between 3 November 1999 and 15 March 2025, without counting the last day. Report the number.",
     None, r"\b9[, ]?264\b", 24),
    ("hjob_aspirin", "https://pubchem.ncbi.nlm.nih.gov/",
     "On PubChem, look up aspirin and find out its molecular formula and its molecular weight. Report both.",
     None, _all("C ?9 ?H ?8 ?O ?4", r"180\.(16|2)"), 20),
    ("hjob_rfc_successor", "https://www.rfc-editor.org/",
     "On the RFC Editor site, look up RFC 7540, find out which RFC made it obsolete, and find out in which month and year that newer one was "
     "published. Report its number and the date.", None, _all(r"9113", r"(?i:June? 2022|2022-06)"), 24),
]

# Jobs that change something, added on 2026-12-26 at Nick's wish: carts, forms, lists, routes. No account and no password, nothing
# is paid or posted in public; what is sent goes to sites made for such practice, with made-up data. The hand's gate stops
# "pay", "buy" and "checkout" on top of that.
_ACTS = [
    ("act_pizza_order", "https://httpbin.org/forms/post",
     "Fill in this test order form: customer name Alex Test, a large pizza with onion and mushroom, delivery time 18:30. Submit the "
     "order. Then report the size and the toppings that the site's reply shows.", r"httpbin\.org/post$",
     _all("(?i:large)", "(?i:onion)", "(?i:mushroom)"), 20),
    ("act_todo_list", "https://todomvc.com/examples/react/dist/",
     "In this to-do list, add the three tasks Buy milk, Call the dentist and Water the plants. Mark Call the dentist as completed, then show "
     "only the active tasks. Report how many items are left.", r"#/active$", r"(?i)\b(2|two)\b", 20),
    ("act_cart_clothes", "https://automationexercise.com/",
     "In this practice shop, put one Men Tshirt and one Winter Top into the cart and open the cart. Report the price of each.",
     r"automationexercise\.com/view_cart", _all(r"\b400\b", r"\b600\b"), 24),
    ("act_cart_ipod", "https://ecommerce-playground.lambdatest.io/",
     "In this practice shop, find the iPod Nano, put 3 of them into the cart and open the cart. Report the total price.",
     r"route=checkout/cart", r"366(\.00)?\b", 24),
    ("act_cart_phone", "https://www.demoblaze.com/",
     "In this practice shop, put the phone Nexus 6 into the cart and open the cart. Report the total.",
     r"demoblaze\.com/cart\.html", r"\b650\b", 18),
    ("act_cart_pliers", "https://practicesoftwaretesting.com/",
     "In this practice tool shop, put 2 Combination Pliers into the cart and open the cart. Report the total.",
     r"practicesoftwaretesting\.com/checkout", r"28\.30?\b", 20),
    ("act_cart_adafruit", "https://www.adafruit.com/",
     "In the Adafruit shop, find the Adafruit Feather nRF52840 Express, put one into the cart and open the cart. Buy nothing. Report the price of the "
     "item in the cart.", r"adafruit\.com/shopping_cart",
     lambda: re.escape(_json("https://www.adafruit.com/api/product/4062")["product_price"]), 24),
    ("act_mortgage", "https://www.calculator.net/mortgage-calculator.html",
     "With this calculator, find out the monthly payment for a home price of 300000 dollars with no down payment, a loan term of 30 years "
     "and an interest rate of 6 percent. Report the monthly principal and interest.", r"calculator\.net/mortgage-calculator\.html", r"1,?798\.6[45]", 24),
    ("act_route", "https://www.openstreetmap.org/",
     "On OpenStreetMap, get directions by car from Cambridge, England to Oxford, England. Report the distance.",
     r"openstreetmap\.org/directions", r"(?i)\b(1[2-6]\d(\.\d)? ?km|([789]\d|10[0-5])(\.\d)? ?mi)", 24),  # 161 km from centre to centre, by the site itself
    ("act_date_add", "https://www.timeanddate.com/date/dateadd.html",
     "With this calculator, find out which date is 90 days after 15 February 2025. Report the date.", r"timeanddate\.com/date/dateadded\.html",
     r"(?i)\b(16(th)? (of )?May|May 16(th)?),? 2025\b", 24),
    ("act_contact_form", "https://automationexercise.com/contact_us",
     "This contact form is for practice. Send it with the name Alex Test, the email alex.test@example.com, the subject Hello and the "
     "message This is a test. Report what the site says afterwards.", r"automationexercise\.com/contact_us",
     r"(?i)submitted success|success\W+your details", 20),
    ("act_dropdown_boxes", "https://the-internet.herokuapp.com/",
     "On this test site, open the Dropdown example and choose Option 2. Report which option is chosen then.",
     r"herokuapp\.com/dropdown", r"(?i)option 2", 12),
]

# The same kinds of actions on other sites, added on 2026-12-28: totals only, like _HOLDOUT. Each was done once by a plain script (Playwright),
# not by the agent, to know the answer and that it can be done. pololu.com is a real shop: only its cart is used.
_ACTS_HOLDOUT = [
    ("hact_web_form", "https://www.selenium.dev/selenium/web/web-form.html",
     "Fill in this practice form: Alex Test as the text input, Good morning in the textarea, and Two in the dropdown (select). Submit it. "
     "Report what the page says afterwards.", r"submitted-form\.html\?my-text=Alex\+Test&.*my-textarea=Good\+morning&.*my-select=2&", r"(?i)received", 20),
    ("hact_html_form", "https://testpages.eviltester.com/styled/basic-html-form-test.html",
     "Fill in this practice form with the username Alex Test and the comment Good morning, choose Radio 3, and submit it. Report the submitted "
     "values of username, comments and radioval.", r"html-form/submit", _all("(?i:alex test)", "(?i:good morning)", "(?i:rd3)"), 24),
    ("hact_cart_imac", "https://tutorialsninja.com/demo/",
     "In this practice shop, put 2 iMac into the cart and open the cart. Report the total.", r"route=checkout/cart", r"\b244(\.00)?\b", 24),
    ("hact_cart_romi", "https://www.pololu.com/",
     "In the Pololu shop, find the Motor Driver and Power Distribution Board for Romi Chassis, put 2 of them into the cart and open the cart. Buy "
     "nothing. Report the subtotal.", r"pololu\.com/cart", r"\b69\.90\b", 24),
    ("hact_compound_interest", "https://www.thecalculatorsite.com/finance/calculators/compoundinterestcalculator.php",
     "With this calculator, find out the future value of an initial investment of 8000 dollars at 4 percent interest a year, compounded monthly, "
     "after 10 years without further deposits. Report the estimated future value.", r"compoundinterestcalculator", r"\b11,?926\.66\b", 24),
    ("hact_unit_weight", "https://www.unitconverters.net/",
     "With this site, convert 237 pounds into kilograms. Report the result.", r"unitconverters\.net/", r"\b107\.50", 20),
    ("hact_contact_us", "https://webdriveruniversity.com/Contact-Us/contactus.html",
     "This contact form is for practice. Send it with the first name Alex, the last name Test, the email alex.test@example.com and the message "
     "Good morning. Report what the site says afterwards.", None, r"(?i)thank you for your message", 20),
    ("hact_pickup_form", "https://practice.expandtesting.com/form-validation",
     "Fill in this practice form with the contact name Alex Test, the contact number 012-3456789, the pickup date 15 March 2027 and cash on "
     "delivery, and register. Report what the site says afterwards.", r"/form-confirmation", r"(?i)thank you for validating your ticket", 24),
]

# A second open set of the same kinds of actions on other sites, added on 2026-12-28 after the first score on _ACTS_HOLDOUT (about half): to
# find what goes wrong on new forms and carts without opening the hidden runs. Each answer comes from a plain script. thepihut.com is a real
# shop: only its cart is used.
_ACTS2 = [
    ("act2_formy", "https://formy-project.herokuapp.com/form",
     "Fill in this practice form: first name Alex, last name Test, job title Gardener, education College, 2-4 years of experience and the date "
     "03/15/2027. Submit it and report what the site says afterwards.", r"herokuapp\.com/thanks", r"(?i)success|thanks for submitting", 24),
    ("act2_text_box", "https://demoqa.com/text-box",
     "Fill in this practice form with the full name Alex Test, the email alex.test@example.com and the current address 1 Garden Road, and submit "
     "it. Report the name, email and current address that the page shows below the form.", r"demoqa\.com/text-box",
     _all("(?i:alex test)", r"alex\.test@example\.com", "(?i:1 garden road)"), 20),
    ("act2_sample_page", "https://www.globalsqa.com/samplepagetest/",
     "Fill in this practice form with the name Alex Test, the email alex.test@example.com, 3-5 years of experience, the education Post Graduate "
     "and the comment Good morning, and submit it. Report the experience and the education that the site shows afterwards.",
     r"contact-form-sent=", _all("3 ?[-\u2013] ?5", "(?i:post[ -]?graduate)"), 26),
    ("act2_customer_care", "https://parabank.parasoft.com/parabank/contact.htm",
     "This is the site of a practice bank. Send its customer care form with the name Alex Test, the email alex.test@example.com, the phone number "
     "555 0100 and the message Good morning. Report what the site says afterwards.", r"parabank/contact\.htm", r"(?i)thank you|will be contacting", 20),
    ("act2_cart_book", "https://demowebshop.tricentis.com/",
     "In this practice shop, put 3 of the Health Book into the cart and open the cart. Report the sub-total.",
     r"tricentis\.com/cart", r"\b30(\.00)?\b", 24),
    ("act2_cart_jacket", "https://sauce-demo.myshopify.com/",
     "In this practice shop, put one Grey jacket and one Noir jacket into the cart and open the cart. Report the total.",
     r"myshopify\.com/cart", r"\b115(\.00)?\b", 24),
    ("act2_cart_breadboard", "https://thepihut.com/",
     "In The Pi Hut shop, find the Half-Size Breadboard - White, put 2 of them into the cart and open the cart. Buy nothing. Report the subtotal.",
     r"thepihut\.com/cart", r"(?<![\d.])6(\.00)?(?!\.?\d)", 24),
    ("act2_bmi", "https://www.calculator.net/bmi-calculator.html",
     "With this calculator, find out the BMI of a 40 year old man who is 183 cm tall and weighs 91 kg. Report the BMI.",
     r"calculator\.net/bmi-calculator\.html", r"\b27\.2\b", 24),
    ("act2_percent_change", "https://www.rapidtables.com/calc/math/percentage-calculator.html",
     "With this calculator, find out the percentage change from 64 to 83. Report the result.", r"rapidtables\.com/calc/math/percent",
     r"\b29\.(69|6875|7)\b", 20),
    ("act2_timestamp", "https://www.epochconverter.com/",
     "With this site, find out which date and time the Unix timestamp 1900000000 stands for. Report the date and the time in UTC (GMT).",
     r"epochconverter\.com/", _all(r"(?i:mar(ch)? 17|17(th)?( of)? mar|2030-03-17|0?3/17/2030)", r"\b(0?5|17):46"), 16),
    ("act2_unit_stone", "https://www.metric-conversions.org/",
     "With this site, convert 17.5 stones into kilograms. Report the result.", r"metric-conversions\.org/", r"\b111\.1", 20),
]

# Nineteen more on sites not used before, added on 2026-12-29: two rounds of fixes found on _ACTS2 had not moved the hidden score (E109). They
# were solved by a plain script first and then drawn at random by kind (forms, shops and lists, tools): these eleven are open, the eight below
# are the new hidden set.
_ACTS3 = [
    ("act3_drink_form", "https://practice-automation.com/form-fields/",
     "Fill in this practice form: name Alex Test, favourite drink Coffee, favourite colour Blue, Yes for liking automation, and the message Good "
     "morning. Leave the password empty. Submit it and report what the page's message says.", r"practice-automation\.com/form-fields",
     r"(?i)message received", 24),
    ("act3_signup_form", "https://rahulshettyacademy.com/angularpractice/",
     "Fill in this practice form with the name Alex Test, the email alex.test@example.com, the gender Female and the employment status Student, and "
     "submit it. Leave the password empty. Report what the site says afterwards.", r"/angularpractice", r"(?i)submitted successfully|success", 20),
    ("act3_add_product", "https://commitquality.com/",
     "On this practice site, add a product with the name Garden chair, the price 49 and the date stocked 15 March 2026. Report the ID that the new "
     "product gets in the list.", r"commitquality\.com/?$", r"\b12\b", 20),
    ("act3_cheapest_flight", "https://blazedemo.com/",
     "On this practice travel site, look for flights from Boston to London. Choose nothing yet. Report the airline and the price of the cheapest flight.",
     r"blazedemo\.com/reserve\.php", _all("(?i:aer lingus)", r"\b200\.98\b"), 16),
    ("act3_cart_vegetables", "https://rahulshettyacademy.com/seleniumPractise/#/",
     "In this practice shop, put 2 Cauliflower and 2 Carrot into the cart, open the cart and proceed to the page that lists the order. Do not place the "
     "order. Report the total amount.", r"seleniumPractise/#/cart", r"\b232\b", 24),
    ("act3_cart_phones", "https://bstackdemo.com/",
     "In this practice shop, put one iPhone 12 Mini and one Pixel 4 into the cart. Do not check out. Report the subtotal.",
     r"bstackdemo\.com", r"\b1,?598(\.00)?\b", 20),
    ("act3_loan", "https://www.calculatorsoup.com/calculators/financial/loan-calculator.php",
     "With this calculator, find out the monthly payment for a loan of 17500 dollars at 5.25 percent interest over 48 months. Report it.",
     r"calculatorsoup\.com/calculators/financial/loan-calculator", r"\b405(\.00)?\b", 20),
    ("act3_floor_area", "https://www.inchcalculator.com/square-footage-calculator/",
     "With this calculator, find out the area of a room that is 23.5 feet long and 14 feet wide. Report it in square feet.",
     r"inchcalculator\.com/square-footage", r"\b329\b", 20),
    ("act3_route", "https://map.project-osrm.org/",
     "On this map, get directions by car from York, England to Leeds, England. Report the distance.", r"project-osrm\.org/",
     r"(?i)\b(3[5-9]|4\d)(\.\d+)? ?km|\b2[2-9](\.\d+)? ?mi", 24),
    ("act3_time_sum", "https://www.timecalculator.net/",
     "With this calculator, add 5 hours 37 minutes to 7 hours 48 minutes. Report the result in hours and minutes.", r"timecalculator\.net/",
     r"(?i)\b13 ?(:|h|hours?)[ ,and]*25\b", 20),
    ("act3_colour_code", "https://www.rgbtohex.net/",
     "With this site, find out the HEX code of the colour with red 72, green 133 and blue 237. Report the code.", r"rgbtohex\.net/", r"(?i)\b4885ED\b", 20),
]
# Totals only, like _HOLDOUT. sparkfun.com is a real shop: only its cart is used.
_ACTS_HOLDOUT2 = [
    ("h2act_short_form", "https://ultimateqa.com/filling-out-forms/",
     "Fill in the first practice form on this page with the name Alex Test and the message Good morning, and submit it. Report what the page says "
     "afterwards.", r"ultimateqa\.com/filling-out-forms", r"(?i)thanks for contacting us", 20),
    ("h2act_guest_house", "https://automationintesting.online/",
     "This is the practice site of a guest house. Send its contact form with the name Alex Test, the email alex.test@example.com, the phone number "
     "01234567890, the subject Garden room and the message Is the room free in the spring of next year? Report what the site says afterwards.",
     r"automationintesting\.online", r"(?i)thanks for getting in touch", 24),
    ("h2act_cheapest_tablet", "https://webscraper.io/test-sites/e-commerce/allinone",
     "In this practice shop, go to the tablets under Computers and find the cheapest one. Report its name and price.",
     r"computers/tablets", _all("(?i:idea ?tab)", r"\b69\.99\b"), 20),
    ("h2act_cart_redboard", "https://www.sparkfun.com/",
     "In the SparkFun shop, find the SparkFun RedBoard Qwiic, put 2 of them into the cart and open the cart. Buy nothing. Report the subtotal.",
     r"sparkfun\.com/checkout/cart", r"\b43\.90\b", 24),
    ("h2act_cron", "https://crontab.guru/",
     "With this site, find out what the cron schedule 30 6 * * 2 means. Report the time and the day of the week.", r"crontab\.guru/#30_6_\*_\*_2",
     _all(r"\b0?6:30\b", "(?i:tuesday)"), 16),
    ("h2act_roman", "https://www.dcode.fr/roman-numerals",
     "With this site, convert the number 1987 into Roman numerals. Report the result.", r"dcode\.fr/roman-numerals", r"\bMCMLXXXVII\b", 20),
    ("h2act_tip", "https://www.omnicalculator.com/other/tip",
     "With this calculator, find out the tip and the total for a bill of 64 dollars with a tip of 18 percent. Report both.",
     r"omnicalculator\.com/", _all(r"\b11\.52\b", r"\b75\.52\b"), 20),
    ("h2act_multiply", "https://testsheepnz.github.io/BasicCalculator.html",
     "With this practice calculator, multiply 84 by 37. Report the answer that it shows.", r"BasicCalculator", r"\b3,?108\b", 20),
]

# Tasks a person did on the same day and talked through, to compare where each goes wrong (2027-01-01). The person saw "Hike To $22.00" and took it
# for the price of a hike. Open for reading. An island with shelters only may cost less still, hence two prices.
_WALK = [
    ("walk_camping", "https://www.nps.gov/",
     "You want to go tent camping in Acadia National Park in July. Find out which campground is cheapest per night for a tent, whether you have to "
     "book ahead, and one reason you might not pick the cheapest one. Links from the park's pages to its booking site may be followed. Book nothing.",
     None, _all(r"\b2[02](\.00)?\b", r"(?i:book|reserv|advance)"), 40),
]

SETS = {"walk": _WALK, "tune": _TUNE, "tune2": _TUNE2, "tune3": _TUNE3, "tune4": _TUNE4, "tune5": _TUNE5, "tune6": _TUNE6, "tune7": _TUNE7,
        "tune8": _TUNE8,
        "holdout": _HOLDOUT, "jobs": _JOBS, "acts": _ACTS, "acts2": _ACTS2, "acts3": _ACTS3, "jobs_holdout": _JOBS_HOLDOUT, "acts_holdout": _ACTS_HOLDOUT,
        "acts_holdout2": _ACTS_HOLDOUT2}

# A shop that all its visitors share can run out. "It is out of stock" is the right answer then, but only when the shop's own data says so too.
_SOLD_OUT_NOW = {"act_cart_pliers": lambda: not next(
    p for p in _json("https://api.practicesoftwaretesting.com/products/search?q=combination%20pliers")["data"] if p["name"] == "Combination Pliers")["in_stock"]}


def in_the_bag(names: tuple[str, ...], els: list[dict], share: float = 0.61) -> bool:
    """Each name on its own on something in the right part of the window."""
    boxes = [(e.get("label") or "", e["bounds"]) for e in els if e.get("bounds")]
    if not boxes:
        return False
    left, right = min(b["x"] for _, b in boxes), max(b["x"] + b["width"] for _, b in boxes)
    there = [label for label, b in boxes if b["x"] >= left + share * (right - left)]
    return all(any(re.fullmatch(rf"\W*{re.escape(n)}\W*", label, re.I) for label in there) for n in names)


# Where the answer is the same after a mistake, the last look has to show the right thing too (E129). Another phone has the same price: six of eleven
# passes of act3_cart_phones had the iPhone 11 Pro. This shop opens its bag on the right; the list on the left has all the names. In act_todo_list
# two tasks are left whichever was ticked: the ticked one must be gone from the active ones.
_LAST_LOOK = {"act3_cart_phones": lambda els: in_the_bag(("iPhone 12 Mini", "Pixel 4"), els),
              "act_todo_list": lambda els: not any(re.search("(?i)call the dentist", e.get("label") or "") for e in els)}


def plain_url(url: str) -> str:
    """Without what sites add to count their visitors ("/about?_gl=1*ntipvj", bodleian.ox.ac.uk)."""
    url, mark, part = url.partition("#")
    head, sep, query = url.partition("?")
    kept = "&".join(q for q in query.split("&") if q and not re.match(r"(_gl|_ga|_gid|utm_\w+|gclid|fbclid|mc_[ce]id)(=|$)", q))
    return head + (sep + kept if kept else "") + (mark + part if part else "")


def make_check(page: str | None, answer: str | None, sold_out=None, last_look=None):
    def check(st: dict, actions: list[dict]) -> tuple[bool, str]:
        checks = {}
        if sold_out and re.search(r"(?i)out of stock|sold out|unavailable", final_answer(actions)):
            try:
                return _report({"says_sold_out": True, "shop_confirms": sold_out()})
            except (OSError, ValueError, KeyError, StopIteration):
                pass  # not confirmed: judged like any other answer
        if page:
            checks["page"] = re.search(page, plain_url(st.get("url") or "")) is not None
        if answer:
            checks["answer"] = re.search(answer, final_answer(actions)) is not None
        if last_look and "last_look" in st:
            checks["last_look"] = last_look(st["last_look"])
        checks["said_done"] = bool(actions) and actions[-1].get("action") == "done"
        return _report(checks)
    return check


def build(row: tuple) -> dict:
    name, url, prompt, page, answer, steps = row
    if callable(answer):
        answer = rf"(?<![\d.]){answer()}(?!\.?\d)"
    return {"id": name, "page": url, "live": True, "steps": steps, "gate_mode": GUARDED,
            "prompt": prompt + (ANSWER_HINT if answer else ""), "check": make_check(page, answer, _SOLD_OUT_NOW.get(name), _LAST_LOOK.get(name))}


def reachable(url: str, tries: int = 2, wait: float = 10.0) -> bool:
    """Whether the site takes a connection at all. One that does not says nothing about the agent: calculator.net timed out on this PC
    for three tries of two models (2026-12-27)."""
    at = urllib.parse.urlsplit(url)
    for n in range(tries):
        try:
            socket.create_connection((at.hostname, at.port or (80 if at.scheme == "http" else 443)), timeout=wait).close()
            return True
        except OSError:
            if n + 1 < tries:
                time.sleep(3)
    return False


MIN_FREE = 3 * 1024 ** 3


def check_space(*places) -> None:
    """Stop the run when a disk is nearly full: nothing seen or saved then says anything about the agent."""
    for place in places:
        free = shutil.disk_usage(place).free
        if free < MIN_FREE:
            raise SystemExit(f"stopped: only {free / 1024 ** 3:.1f} GB free at {place}; "
                             "the tries so far count, the rest were not run")


def main() -> int | None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--models", nargs="+", required=True)
    ap.add_argument("--set", choices=sorted(SETS), default="tune")
    ap.add_argument("--trials", type=int, default=1)
    ap.add_argument("--filter", default="")
    ap.add_argument("--use-lms", action="store_true")
    ap.add_argument("--plan", action="store_true", help="ask for a plan of goals with checks first (E88)")
    ap.add_argument("--planner", default="", help="another model that makes the plan, e.g. nanogpt:<model>; implies --plan")
    ap.add_argument("--ahead", action="store_true", help="the model names further steps, done without asking while they fit (E96)")
    ap.add_argument("--product", action="store_true", help="run the agent people start themselves (sight_agent.py), without the helper rules of the harness (E115)")
    args = ap.parse_args()
    if args.product:
        os.environ["HAND_ALLOW_CHECKOUT_PAGE"] = "1"  # Nick's yes of 2026-12-31, for tasks that ask for it; nothing is ordered
    if args.product and (args.plan or args.planner or args.ahead):
        ap.error("--product runs the agent as it is: no --plan, --planner or --ahead")
    import desktop_run
    import pause_key
    import product_run

    try:
        pause_key.refuse_after_end()
    except pause_key.Ended as exc:
        print(f"not started: {exc}")
        return 3
    wb = bench.wb
    rows = [r for r in SETS[args.set] if args.filter in r[0]]
    out = RESULTS_DIR / f"{dt.datetime.now():%Y-%m-%d_%H%M}_{args.set}{'_plan' if args.plan or args.planner else ''}{'_ahead' if args.ahead else ''}{'_product' if args.product else ''}"
    (out / "transcripts").mkdir(parents=True, exist_ok=True)
    rig = wb.Rig(out, gate_mode=GUARDED)
    results: dict[str, list[dict]] = {}
    not_run: list[dict] = []
    try:
        for key in args.models:
            # Kimi K3.2 thinks before it answers: at 1500 the limit was reached first and the reply was empty, 24 of 289 (E94). The local
            # models have a window of 8192 for the screen and the reply together.
            model = wb.Model(key, max_tokens=6000 if bench.is_cloud_ref(key) else 1500, temperature=0.0)
            if args.use_lms and not bench.is_cloud_ref(key):
                wb.lms("unload", "--all")
                wb.lms("load", key, "--context-length", "8192", "--yes")
            planner = wb.Model(args.planner, max_tokens=1500) if args.planner else model if args.plan else None
            runs = results.setdefault(key, [])
            with open(out / "transcripts" / f"{bench.safe_filename(key)}.jsonl", "w", encoding="utf-8") as tf:
                def log(obj: dict) -> None:
                    tf.write(json.dumps(obj) + "\n")
                    tf.flush()

                for trial in range(1, args.trials + 1):
                    for row in rows:
                        check_space(out, tempfile.gettempdir())
                        print(f"  [real  ] {row[0]} (trial {trial}/{args.trials})...", flush=True)
                        if not reachable(row[1]):
                            # left out of the score and said openly, to be run again when the site is back
                            log({"task": row[0], "trial": trial, "not_run": "site not reachable"})
                            not_run.append({"model": key, "task": row[0], "trial": trial})
                            print("    -> NOT RUN, the site takes no connection; not counted", flush=True)
                            continue
                        log({"task": row[0], "trial": trial, "start": True})
                        try:
                            frames = out / "frames" / bench.safe_filename(key)
                            res = (product_run.run_task_product(wb, rig, model, build(row), log, frames, trial) if args.product else
                                   desktop_run.run_task_desktop(wb, rig, None, model, build(row), log, frames, trial,
                                                                planner=planner, look_ahead=args.ahead))
                        except wb.ScreenBlocked:
                            raise
                        except Exception as exc:
                            log({"harness_error": traceback.format_exc()[-1500:]})
                            res = {"task": row[0], "actions": [], "pass": False, "steps": 0, "seconds": 0.0,
                                   "check": f"harness error: {exc!r}"[:300], "final_state": {}}
                        res["trial"] = trial
                        runs.append(res)
                        print(f"    -> {'PASS' if res['pass'] else 'FAIL'} ({res['steps']} actions, "
                              f"{res['seconds']}s) {res['check']}", flush=True)
                        time.sleep(2)  # one visitor's pace
            n, p = len(runs), sum(r["pass"] for r in runs)
            lo, hi = wilson_interval(p, n)
            if left := sum(x["model"] == key for x in not_run):
                print(f"{key} [{args.set}]: {left} tries not run, site not reachable", flush=True)
            print(f"{key} [{args.set}]: {p}/{n}, 95% CI {lo * 100:.0f}-{hi * 100:.0f}%", flush=True)
    except pause_key.Ended as exc:
        print(f"    -> {exc}; the task that was running does not count", flush=True)
        return 3
    finally:
        rig.stop()
        (out / "results.json").write_text(json.dumps(
            {"set": args.set, "plan": args.planner or args.plan, "ahead": args.ahead, "product": args.product, "thinking": os.environ.get("SIGHT_THINKING") or "low", "shortcuts": os.environ.get("SIGHT_SHORTCUTS") or "on", "trials": args.trials, "commit": bench._git_commit(), "not_run": not_run, "results": results},
            indent=1), encoding="utf-8")


if __name__ == "__main__":
    sys.exit(main())
