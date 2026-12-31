# icon file name -> our name; None = unclear, leave out; "other" = none of ours
import re,pathlib,collections
ROOT=pathlib.Path("sets")
R=[("Cart",r"(shopping-?)?(cart|basket|trolley)(-shopping|-outline|-simple|-large|-\d)?|shopping-?(bag|cart|basket)(-\d)?|(bag|cart|basket)(-handle|-alt)?|local-mall|handbag(-simple)?|bag-shopping|(paper-?|tote-?)bag|shopping"),
("Close",r"x|close|times|xmark|x-lg|close-small|window-close-simple"),
("Menu",r"menu(-\d)?|list|bars|navicon|three-bars|reorder|dehaze|menu-(alt|left|right)|bars-\d(-bottom-(left|right))?|menu-deep"),
("Search",r"search|magnify|magnifying-glass|magnifier"),
("Account",r"user|person|account|profile|user-circle|circle-user|person-circle|account-circle|users?-round|circle-user-round|user-(simple|large)"),
("Like",r"heart|favorite|favourite|heart-straight"),
("Minus",r"minus|dash|dash-lg|remove|minus-small|(minus|dash|remove)-circle|circle-minus|do-not-disturb-on|(minus|dash)-(box|square)|square-minus|indeterminate-check-box"),
("Add",r"plus|add|plus-lg|plus-small|(plus|add)-circle|circle-plus|(plus|add)-(box|square)|square-plus|control-point|plus-thick"),
("Settings",r"settings|gear|cog|cog-\d(-tooth)?|gear-six|settings-sharp|gear-wide(-connected)?"),
("Home",r"home(-\d)?|house(-\w+)?|house-simple"),
("Share",r"share(-\d)?|share-(alt|variant|network|nodes|social|fat)|share-android|share-nodes|ios-share"),
("Delete",r"trash(-\d|-can|-simple|-alt)?|delete|bin|garbage|trashcan"),
("Edit",r"edit(-\d)?|pencil(-\w+)?|pen|pencil-simple|create|pen-to-square|square-pen"),
("Download",r"download|tray-arrow-down|file-download|cloud-arrow-down|download-simple"),
("Play",r"play|play-arrow|player-play|play-circle|circle-play"),
("Pause",r"pause|player-pause|pause-circle|circle-pause"),
("Filter",r"filter|funnel|filter-(alt|variant|list)|tune|funnel-simple"),
("Calendar",r"calendar(-\w+)?|calendar-(today|blank|dots|month|event)"),
("Notifications",r"bell|notifications|bell-simple"),
("Location",r"map-pin|location|location-on|map-marker|pin-drop|geo-alt|place|location-dot|location-pin"),
("Mail",r"mail|envelope|email|envelope-simple"),
("Phone",r"phone|call|telephone"),
("ChevronLeft",r"(chevron|caret|angle)-left|(navigate|chevron)-before|arrow-back-ios|keyboard-arrow-left"),
("ChevronRight",r"(chevron|caret|angle)-right|navigate-next|arrow-forward-ios|keyboard-arrow-right"),
("ChevronDown",r"(chevron|caret|angle)-down|expand-more|keyboard-arrow-down|arrow-drop-down"),
("ChevronUp",r"(chevron|caret|angle)-up|expand-less|keyboard-arrow-up|arrow-drop-up"),
("Back",r"arrow-left|arrow-back|left-arrow-alt|arrow-left-alt|arrow-small-left|arrow-narrow-left"),
("Forward",r"arrow-right|arrow-forward|right-arrow-alt|arrow-right-alt|arrow-small-right|arrow-narrow-right"),
("Up",r"arrow-up|arrow-upward|up-arrow-alt|arrow-narrow-up"),
("More",r"more-(horiz|vert|horizontal|vertical)|ellipsis(-(vertical|horizontal))?|dots(-(horizontal|vertical|three|three-vertical))?|three-dots(-vertical)?|kebab-horizontal"),
("Refresh",r"refresh(-cw|-ccw)?|reload|arrow-clockwise|rotate(-cw|-right)?|sync|arrow-path|arrows-rotate|arrow-rotate-right"),
("Bookmark",r"bookmark|bookmark-simple"),
("Comment",r"(comment|chat|message)(-\w+)?|chat-bubble|message-(square|circle)|chat-(circle|square|bubble)"),
("Volume",r"volume(-(up|high|\d))?|speaker-(high|wave)|volume-high|speaker-simple-high"),
("Help",r"help|question|help-circle|question-circle|circle-help|circle-question|question-mark(-circle)?|circle-question-mark"),
("ThumbsUp",r"thumbs?-up"),("ThumbsDown",r"thumbs?-down"),
("Check",r"check|checkmark|check-lg|done|tick|check-bold"),
("Maximize",r"maximize|fullscreen|expand|arrows-(out|maximize)|window-maximize")]
R=[(n,re.compile(r"(?:%s)"%p)) for n,p in R]
NAMES=[n for n,_ in R]
# words that make an icon look like one of ours without being named so: never use them as "other"
KIN=re.compile(r"letter|hamburger|cart|bag|basket|shop|close|cross|\bx\b|cancel|menu|list|bars|search|magnif|zoom|user|person|account|profile|heart|favo|like|minus|dash|remove|plus|add|gear|cog|setting|home|house|share|trash|delete|edit|pen|download|play|pause|filter|funnel|tune|calendar|event|bell|notif|pin|location|marker|place|mail|envelope|phone|call|chevron|caret|angle|arrow|dots|ellipsis|more|refresh|reload|rotate|sync|bookmark|comment|chat|message|volume|speaker|help|question|thumb|check|done|tick|maximi|fullscreen|expand|google|tab-")
TAIL=re.compile(r"-(fill|filled|bold|thin|light|duotone|regular|solid|outline|outlined|sharp|rounded|round|16|24|48|96|12|line|s|r)$")
def base(p):
    n=re.sub(r"([a-z0-9])([A-Z])",r"\1-\2",p.stem).lower().replace("_","-");n=re.sub(r"^(bxs|bxl|bx|ios|md|logo|ic)-","",n)
    while True:
        m=TAIL.sub("",n)
        if m==n or not m: return n
        n=m
def label(p):
    if re.search(r"sprite|/fonts?/|/font/",p.as_posix()) or p.parent.name=="package": return None
    if re.search(r"/brands/|/logos/|(^|[-_/])(logo|brand|twitter|facebook)[-_]",p.as_posix()) or re.search(r"twitter|^bxl-",p.stem): return "other"
    n=base(p)
    for name,r in R:
        if r.fullmatch(n): return name
    return None if KIN.search(n) else "other"
def files():
    out=[];seen=set()
    for d in sorted(ROOT.iterdir()):
        for p in d.rglob("*.svg"):
            l=label(p)
            k=(d.name,p.parent.name,p.name)
            if l and k not in seen: seen.add(k);out.append((d.name,p,l))
    return out
if __name__=="__main__":
    F=files();c=collections.Counter(l for _,_,l in F);print(len(F));print(c)
    ex=collections.defaultdict(set)
    for _,p,l in F:
        if l!="other":ex[l].add(base(p))
    for k,v in ex.items():print(k,sorted(v)[:14])
