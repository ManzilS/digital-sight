import numpy as np,torch,torch.nn as nn,torch.nn.functional as F,json,math,time,sys
torch.manual_seed(0);dev="cuda";D=np.load("data.npz");C=json.load(open("names.json"));K=len(C);S=32
M=torch.tensor(D["m"]).to(dev);Y=torch.tensor(D["y"]).to(dev);O=C.index("other")
pools=[torch.where(Y==i)[0] for i in range(K)];LE=torch.tensor([len(p) for p in pools],device=dev);PO=torch.stack([torch.cat([p,p.new_zeros(int(LE.max())-len(p))]) for p in pools]);U=lambda n,a,b:torch.rand(n,1,1,1,device=dev)*(b-a)+a
g=torch.linspace(-1,1,96,device=dev);GY,GX=torch.meshgrid(g,g,indexing="ij")
def batch(n):
    y=torch.where(torch.rand(n,device=dev)<.35,torch.full((n,),O,device=dev),torch.randint(0,K-1,(n,),device=dev))
    i=PO[y,(torch.rand(n,device=dev)*LE[y]).long()]
    m=M[i][:,None].float()/255
    s=U(n,.34,1.02);t=torch.zeros(n,2,3,device=dev);sx=1/s.view(-1);r=(torch.rand(n,device=dev)-.5)*.10;asp=1+(torch.rand(n,device=dev)-.5)*.16
    t[:,0,0]=sx*asp*torch.cos(r);t[:,0,1]=-sx*torch.sin(r);t[:,1,0]=sx*torch.sin(r);t[:,1,1]=sx/asp*torch.cos(r)
    fr=(1-s.view(-1)).clamp(min=.08)*.55
    t[:,0,2]=sx*(torch.rand(n,device=dev)*2-1)*fr;t[:,1,2]=sx*(torch.rand(n,device=dev)*2-1)*fr
    m=F.grid_sample(m,F.affine_grid(t,(n,1,96,96),align_corners=False),align_corners=False)
    bg=U(n,0,1);x=bg+(U(n,-.12,.12)*(torch.rand(n,1,1,1,device=dev)<.3))*GX  # page
    # a disc or box behind the icon
    kind=torch.rand(n,1,1,1,device=dev);rad=(s*U(n,1.05,1.5)).clamp(max=1.3);d=torch.where(kind<.5,(GX**2+GY**2).sqrt(),torch.maximum(GX.abs(),GY.abs()))
    on=torch.rand(n,1,1,1,device=dev);pc=U(n,0,1);x=torch.where((on<.3)&(d<rad),pc,x);x=torch.where((on>.82)&((d-rad.clamp(max=.97)).abs()<U(n,.02,.07)),pc,x)
    under=torch.where(on<.3,pc,bg);fg=U(n,0,1);far=torch.where(under>.5,U(n,0,1)*(under-.28),under+.28+U(n,0,1)*(.72-under));fg=torch.where((fg-under).abs()<.28,far,fg).clamp(0,1)
    x=x*(1-m)+fg*m
    # a badge with a number at the upper right, as carts have
    b=(torch.rand(n,1,1,1,device=dev)<.22);cx=U(n,.3,.8);cy=U(n,-.8,-.3);br=U(n,.18,.38);dd=((GX-cx)**2+(GY-cy)**2).sqrt();x=torch.where(b&(dd<br),U(n,0,1),x);x=torch.where(b&((GX-cx).abs()<.05)&((GY-cy).abs()<br*.55),U(n,0,1),x)
    # something next to it (the edge of a word or a line)
    e=(torch.rand(n,1,1,1,device=dev)<.2);x=torch.where(e&(GX>U(n,.86,1))&(torch.sin(GY*U(n,5,30))>0),fg,x)
    e=(torch.rand(n,1,1,1,device=dev)<.12);x=torch.where(e&(GY<U(n,-1,-.8)),U(n,0,1),x);e=(torch.rand(n,1,1,1,device=dev)<.12);x=torch.where(e&(GY>U(n,.8,1)),U(n,0,1),x)
    e=(torch.rand(n,1,1,1,device=dev)<.08);x=torch.where(e&(GX<U(n,-1,-.8)),U(n,0,1),x)
    if torch.rand(1)<.5: x=x+torch.randn_like(x)*.02
    # drawn at its real size, then brought to 32 like the eye does
    z=int(torch.randint(14,49,(1,)));x=F.interpolate(x,(z,z),mode="area");x=F.interpolate(x,(S,S),mode="bilinear",align_corners=False)
    return norm(x),y
def norm(x):
    e=torch.cat([x[:,:,0],x[:,:,-1],x[:,:,:,0],x[:,:,:,-1]],2).median(2,keepdim=True)[0][...,None]
    x=x-e;return x/x.abs().amax((2,3),keepdim=True).clamp(min=.08)
def cb(a,b,s=1):return nn.Sequential(nn.Conv2d(a,b,3,s,1,bias=False),nn.BatchNorm2d(b),nn.ReLU())
class Net(nn.Module):
    def __init__(s):
        super().__init__();s.f=nn.Sequential(cb(2,24),cb(24,40,2),cb(40,56),cb(56,80,2),cb(80,80),cb(80,128,2),cb(128,128));s.o=nn.Linear(128*4,K);s.d=nn.Dropout(.2)
    def forward(s,x):
        h=s.f(torch.cat([x,x.abs()],1));return s.o(s.d(F.adaptive_avg_pool2d(h,2).flatten(1)))
if __name__=="__main__":
    N=int(sys.argv[1]);net=Net().to(dev);print(sum(p.numel() for p in net.parameters()),"weights");opt=torch.optim.AdamW(net.parameters(),2e-3,weight_decay=.02);sch=torch.optim.lr_scheduler.OneCycleLR(opt,4e-3,N);t=time.time()
    w=torch.ones(K,device=dev)
    for i in range(N):
        x,y=batch(384);x=torch.where(torch.rand(len(x),1,1,1,device=dev)<.5,-x,x)
        l=F.cross_entropy(net(x),y,label_smoothing=.05);opt.zero_grad();l.backward();opt.step();sch.step()
        if i%1000==999:
            net.eval()
            with torch.no_grad():
                x,y=batch(4000);p=net(x).argmax(1);print(i+1,"loss %.3f"%l.item(),"right %.3f"%(p==y).float().mean().item(),"named wrongly %.3f"%((p!=y)&(p!=O)).float().mean().item(),"%.0fs"%(time.time()-t),flush=True)
            net.train()
    torch.save(net.state_dict(),"net.pt")
