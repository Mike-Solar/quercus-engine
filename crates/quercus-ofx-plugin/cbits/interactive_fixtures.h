/* Included by quercus_test_plugin.c. All durable state belongs to the
 * instance's ordinary parameters, including the tracker reference frame. */
#include <math.h>
static const char *operation[] = {"startX", "startY", "endX", "endY", "seedFrame", "active"};

static OfxStatus operationOverlay(const char *action, const void *handle,
                                  OfxPropertySetHandle in, OfxPropertySetHandle out)
{
    int down = !strcmp(action, kOfxInteractActionPenDown);
    int motion = !strcmp(action, kOfxInteractActionPenMotion);
    int up = !strcmp(action, kOfxInteractActionPenUp);
    if (!down && !motion && !up)
        return mainEntryInteract(action, handle, in, out);
    void *effect = NULL;
    double x, y, time, pressure;
    if (propGetPointer(in, kOfxPropEffectInstance, 0, &effect) ||
        propGetDouble(in, kOfxInteractPropPenPosition, 0, &x) ||
        propGetDouble(in, kOfxInteractPropPenPosition, 1, &y) ||
        propGetDouble(in, kOfxInteractPropPenPressure, 0, &pressure) ||
        propGetDouble(in, kOfxPropTime, 0, &time))
        return kOfxStatErrValue;
    if (motion && pressure == 0.)
        return kOfxStatReplyDefault;
    record_pen("point",in);
    double values[] = {x,y,x,y,time,1.};
    interact_record("operation %g %g %g\n", x, y, time);
    for (int i = down ? 0 : 2; i < (down ? 6 : 4); i++) {
        OfxStatus st = g_paramSuite->paramSetValue(animation_param(effect, operation[i]), values[i]);
        if (st) return st;
    }
    return kOfxStatOK;
}

typedef struct {
    OfxPropertySetHandle image;
    float *data;
    int stride, bounds[4];
} OperationImage;

static float *operationPixel(OperationImage *img, int x, int y)
{
    int *b = img->bounds;
    if (x < b[0] || x >= b[2] || y < b[1] || y >= b[3]) return NULL;
    return (float *)((char *)img->data + (b[3]-1-y)*img->stride) + 4*(x-b[0]);
}

static OfxStatus operationImage(const void *effect, const char *name, double t, OperationImage *img)
{
    OfxImageClipHandle clip = NULL;
    OfxPropertySetHandle props = NULL;
    OfxStatus st = g_imageEffectSuite->clipGetHandle((OfxImageEffectHandle)effect, name, &clip, &props);
    if (st) return st;
    return getClipPixels(clip,t,&img->image,&img->data,&img->stride,img->bounds);
}

static OfxStatus renderOperation(const void *effect, double t, double *v, int tracker)
{
    OperationImage images[3] = {0};
    OperationImage *dst = images, *src = images+1, *ref = images+2;
    OfxStatus st = operationImage(effect,"Output",t,dst);
    if (!st) st = operationImage(effect,"Source",t,src);
    if (!st && tracker && v[5]) st = operationImage(effect,"Source",v[4],ref);
    if (st) goto release;
    int *b = dst->bounds;
    /* Integer viewport clicks address the pixel below/right of the edge. */
    for (int i=0; i<4; i+=2) {
        v[i]=floor(v[i])+.5;
        v[i+1]=ceil(v[i+1])-.5;
    }
    double dx = v[2]-v[0], dy = v[3]-v[1], len = dx*dx+dy*dy;
    int mx = -1, my = -1;
    if (tracker && v[5]) {
        if (!(v[0]>=ref->bounds[0] && v[0]<ref->bounds[2] &&
              v[1]>=ref->bounds[1] && v[1]<ref->bounds[3])) {
            st = kOfxStatErrValue;
            goto release;
        }
        float *seed = operationPixel(ref,(int)v[0],(int)v[1]);
        double best = HUGE_VAL;
        for (int y=b[3]-1; y>=b[1]; --y) for (int x=b[0]; x<b[2]; ++x) {
            float *p = operationPixel(src,x,y);
            if (!p) continue;
            double score = fabs(p[0]-seed[0])+fabs(p[1]-seed[1])+fabs(p[2]-seed[2]);
            if (score < best) { best = score; mx=x; my=y; }
        }
    }
    for (int y=b[1]; y<b[3]; ++y) {
        if (g_imageEffectSuite->abort((OfxImageEffectHandle)effect)) { st=kOfxStatFailed; break; }
        for (int x=b[0]; x<b[2]; ++x) {
            float *p = operationPixel(src,x,y), *q = operationPixel(dst,x,y);
            if (!p) { st = kOfxStatFailed; goto release; }
            double a=x+.5-v[0], c=y+.5-v[1];
            double u = len ? (a*dx+c*dy)/len : 0.;
            u = u<0 ? 0 : (u>1 ? 1 : u);
            a -= u*dx; c -= u*dy;
            if (v[5] && (tracker ? (x==mx && y==my) : a*a+c*c<=.25)) {
                q[0]=tracker?0.f:1.f; q[1]=tracker?1.f:0.f; q[2]=0.f; q[3]=1.f;
            } else memcpy(q,p,4*sizeof(float));
        }
    }
release:
    for (int i=0; i<3; i++)
        if (images[i].image) g_imageEffectSuite->clipReleaseImage(images[i].image);
    return st;
}

static OfxStatus operationEntry(int tracker, const char *action, const void *effect,
                                OfxPropertySetHandle in, OfxPropertySetHandle out)
{
    interact_record("%s %s\n",tracker?"tracker":"paint",action);
    if (!strcmp(action,kOfxActionDescribe) || !strcmp(action,kOfxImageEffectActionDescribeInContext)) {
        OfxStatus st = describeFilter(effect,0,tracker);
        if (st) return st;
        propSetString(effect,kOfxImageEffectPropSupportedContexts,0,
                      tracker?"OfxImageEffectContextTracker":"OfxImageEffectContextPaint");
        for (int i=0; i<6; i++) {
            OfxPropertySetHandle props = NULL;
            st = g_paramSuite->paramDefine((OfxParamSetHandle)effect,kOfxParamTypeDouble,operation[i],&props);
            if (st) return st;
            g_propSuite->propSetInt(props,kOfxParamPropAnimates,0,0);
        }
        return propSetPointer(effect,kOfxImageEffectPluginPropOverlayInteractV2,0,(void *)operationOverlay);
    }
    if (!strcmp(action,kOfxImageEffectActionRender) ||
        (tracker && !strcmp(action,kOfxImageEffectActionGetFramesNeeded))) {
        double t, v[6];
        if (propGetDouble(in,kOfxPropTime,0,&t)) return kOfxStatFailed;
        for (int i=0; i<6; i++)
            if (g_paramSuite->paramGetValue(animation_param(effect,operation[i]),v+i)) return kOfxStatFailed;
        if (!strcmp(action,kOfxImageEffectActionRender)) return renderOperation(effect,t,v,tracker);
        double range[] = {t,t,v[4],v[4]};
        return propSetDoubleN(out,"OfxImageClipPropFrameRange_Source",v[5]?4:2,range);
    }
    return mainEntry(action,effect,in,out);
}

#define OPERATION_PLUGIN(name,tracker) \
static OfxStatus name##Entry(const char *a,const void *h,OfxPropertySetHandle i,OfxPropertySetHandle o) \
{ return operationEntry(tracker,a,h,i,o); } \
static const OfxPlugin name = {kOfxImageEffectPluginApi,1,"org.quercus.test-plugin." #name,1,0,setHost,name##Entry}
OPERATION_PLUGIN(tracker,1);
OPERATION_PLUGIN(paint,0);
