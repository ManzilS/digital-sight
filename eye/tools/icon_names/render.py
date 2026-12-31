import io,sys,numpy as np,resvg_py,json,concurrent.futures as cf
sys.path.insert(0,".")
from labels import files,NAMES
from PIL import Image,ImageDraw,ImageFont
import glob,random
N=80
def one(a):
    s,p,l=a
    try:
        b=resvg_py.svg_to_bytes(svg_string=p.read_text(encoding="utf-8").replace("currentColor","#000"),width=N,height=N)
        i=Image.open(io.BytesIO(bytes(b))).convert("RGBA");m=np.asarray(i)[...,3]
        if m.shape!=(N,N): j=Image.new("L",(N,N));k=Image.fromarray(m);k.thumbnail((N,N));j.paste(k,((N-k.width)//2,(N-k.height)//2));m=np.asarray(j)
        c=(m>128).mean()
        return (m,l,s) if .004<c<.93 else None
    except Exception: return None
if __name__=="__main__":
    F=files();out=[]
    with cf.ThreadPoolExecutor(6) as p: out=[r for r in p.map(one,F) if r]
    print("icons",len(out),"of",len(F))
    import re as _r
    X=[r for r,(q,p,l) in zip([one(a) for a in F if _r.search(r"twitter-x|x-twitter|brand-x|twitter-x|x-logo|logo-x",a[1].stem)],[a for a in F if _r.search(r"twitter-x|x-twitter|brand-x|twitter-x|x-logo|logo-x",a[1].stem)]) if r];print("X logos",len(X))
    out+=[(m,"other","xlogo") for m,_,_ in X]*(1500//max(1,len(X)))
    # letters, digits and words are no icons
    random.seed(0);fonts=[f for f in glob.glob("C:/Windows/Fonts/*.ttf") if any(k in f.lower() for k in("arial","segoeui","calibri","verdana","tahoma","georgia","times","trebuc","cour","consola","cambria","bahn"))]
    T="ABCDEFGHIJKLMNOPQRSTUVWYZabcdefghijklmnopqrstuvwyz0123456789$%&#@"
    for _ in range(9000):
        t="".join(random.choice(T) for _ in range(random.choice([1,1,1,2,2,3,4,6])))
        i=Image.new("L",(N,N));d=ImageDraw.Draw(i);s=random.randint(18,76)
        f=ImageFont.truetype(random.choice(fonts),s);x=d.textbbox((0,0),t,font=f)
        while x[2]-x[0]>N and s>10: s-=4;f=ImageFont.truetype(f.path,s);x=d.textbbox((0,0),t,font=f)
        d.text(((N-x[2]+x[0])/2-x[0],(N-x[3]+x[1])/2-x[1]),t,fill=255,font=f);out.append((np.asarray(i),"other","text"))
    for _ in range(3000): # empty boxes, discs, rings, blank, blobs
        i=Image.new("L",(N,N));d=ImageDraw.Draw(i);k=random.randrange(5);a=random.randint(0,20);b=[a,a,N-a,N-a]
        if k==0:d.rounded_rectangle(b,random.randint(0,14),outline=255,width=random.randint(2,8))
        if k==1:d.ellipse(b,outline=255,width=random.randint(2,8))
        if k==2:d.ellipse(b,fill=255)
        if k==3:i=Image.fromarray(np.random.randint(0,255,(5,5),np.uint8)).resize((N,N),3)
        out.append((np.asarray(i),"other","shape"))
    C=NAMES+["other"]
    np.savez("data.npz",m=np.stack([o[0] for o in out]),y=np.array([C.index(o[1]) for o in out]),s=np.array([o[2] for o in out]));json.dump(C,open("names.json","w"));print(len(out),len(C))
