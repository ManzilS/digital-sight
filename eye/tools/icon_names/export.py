import torch,json,numpy as np,onnxruntime as rt,sys
from train import Net,C
n=Net();n.load_state_dict(torch.load("net.pt",map_location="cpu"));n.eval()
class P(torch.nn.Module):
    def __init__(s):super().__init__();s.n=n
    def forward(s,x):
        h=s.n.f(torch.cat([x,x.abs()],1));h=torch.cat([h[:,:,a:a+2,b:b+2].mean((2,3))[:,:,None] for a in(0,2) for b in(0,2)],2).flatten(1);return torch.softmax(s.n.o(h),1)
m=P().eval();x=torch.randn(1,1,32,32);assert torch.allclose(m(x),torch.softmax(n(x),1),atol=1e-5)
torch.onnx.export(m,(x,),sys.argv[1],input_names=["x"],output_names=["p"],opset_version=17,dynamo=False)
s=rt.InferenceSession(sys.argv[1]);o=s.run(None,{"x":x.numpy()})[0];print("same",np.abs(o-m(x).detach().numpy()).max());print('", "'.join(C))
