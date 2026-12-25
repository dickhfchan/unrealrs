// Blueprint library functions: `bpcall <Library>.<Function> <arg> ...` calls a BlueprintCallable
// function of a stock function library by name through reflection (as a Blueprint node would) and
// reports what it returns as a `BPCall` event, so unrealrs's Blueprint script functions can be
// compared with Unreal's. `bplist <Library> [filter]` logs the library's functions and their
// parameters.
//
// Arguments are given in the parameters' order, one token each: numbers, true/false, x,y,z for a
// vector, pitch,yaw,roll for a rotator, and strings as written (quotes stripped, ~ for a space).
// Results: numbers with up to six decimals (as positions are recorded), true/false, strings as
// they are, (X=..,Y=..,Z=..) and (P=..,Y=..,R=..); out parameters follow the return value.

#include "ConformanceFramework.h"

#include "UObject/Class.h"
#include "UObject/UnrealType.h"

DEFINE_LOG_CATEGORY_STATIC(LogUnrealRsBlueprint, Log, All);

namespace
{
	FString Num6(double V)
	{
		if (FMath::IsNaN(V))
		{
			return TEXT("nan");
		}
		if (!FMath::IsFinite(V))
		{
			return V > 0 ? TEXT("inf") : TEXT("-inf");
		}
		FString S = FString::Printf(TEXT("%.6f"), V);
		while (S.Contains(TEXT(".")) && (S.EndsWith(TEXT("0")) || S.EndsWith(TEXT("."))))
		{
			S.LeftChopInline(1);
		}
		return S == TEXT("-0") ? TEXT("0") : S;
	}

	UClass* Library(const FString& Name)
	{
		UClass* Class = FindObject<UClass>(FTopLevelAssetPath(TEXT("/Script/Engine"), FName(*Name)));
		if (!Class)
		{
			UE_LOG(LogUnrealRsBlueprint, Error, TEXT("no library class /Script/Engine.%s"), *Name);
		}
		return Class;
	}

	bool IsOutput(const FProperty* P)
	{
		return P->HasAnyPropertyFlags(CPF_ReturnParm) ||
			(P->HasAnyPropertyFlags(CPF_OutParm) && !P->HasAnyPropertyFlags(CPF_ReferenceParm));
	}

	FString TypeOf(const FProperty* P)
	{
		if (const FStructProperty* S = CastField<FStructProperty>(P))
		{
			return S->Struct->GetName();
		}
		return P->GetClass()->GetName();
	}

	bool Triple(const FString& Text, double Out[3])
	{
		TArray<FString> Parts;
		Text.ParseIntoArray(Parts, TEXT(","), false);
		if (Parts.Num() != 3)
		{
			return false;
		}
		for (int32 i = 0; i < 3; ++i)
		{
			Out[i] = FCString::Atod(*Parts[i]);
		}
		return true;
	}

	bool SetArg(FProperty* P, void* Value, const FString& Token)
	{
		if (FDoubleProperty* D = CastField<FDoubleProperty>(P))
		{
			D->SetPropertyValue(Value, FCString::Atod(*Token));
			return true;
		}
		if (FFloatProperty* F = CastField<FFloatProperty>(P))
		{
			F->SetPropertyValue(Value, (float)FCString::Atod(*Token));
			return true;
		}
		if (FIntProperty* I = CastField<FIntProperty>(P))
		{
			I->SetPropertyValue(Value, (int32)FCString::Atoi64(*Token));
			return true;
		}
		if (FInt64Property* L = CastField<FInt64Property>(P))
		{
			L->SetPropertyValue(Value, FCString::Atoi64(*Token));
			return true;
		}
		if (FByteProperty* Y = CastField<FByteProperty>(P))
		{
			Y->SetPropertyValue(Value, (uint8)FCString::Atoi(*Token));
			return true;
		}
		if (FBoolProperty* B = CastField<FBoolProperty>(P))
		{
			B->SetPropertyValue(Value, Token == TEXT("true"));
			return true;
		}
		if (FStrProperty* S = CastField<FStrProperty>(P))
		{
			FString Text = Token;
			if (Text.Len() >= 2 && Text.StartsWith(TEXT("\"")) && Text.EndsWith(TEXT("\"")))
			{
				Text = Text.Mid(1, Text.Len() - 2);
			}
			S->SetPropertyValue(Value, Text.Replace(TEXT("~"), TEXT(" ")));
			return true;
		}
		if (FStructProperty* St = CastField<FStructProperty>(P))
		{
			double T[3];
			if (St->Struct == TBaseStructure<FVector>::Get() && Triple(Token, T))
			{
				*static_cast<FVector*>(Value) = FVector(T[0], T[1], T[2]);
				return true;
			}
			if (St->Struct == TBaseStructure<FRotator>::Get() && Triple(Token, T))
			{
				*static_cast<FRotator*>(Value) = FRotator(T[0], T[1], T[2]);
				return true;
			}
		}
		UE_LOG(LogUnrealRsBlueprint, Error, TEXT("cannot pass '%s' as %s %s"), *Token, *TypeOf(P), *P->GetName());
		return false;
	}

	FString Result(FProperty* P, const void* Value)
	{
		if (const FDoubleProperty* D = CastField<FDoubleProperty>(P))
		{
			return Num6(D->GetPropertyValue(Value));
		}
		if (const FFloatProperty* F = CastField<FFloatProperty>(P))
		{
			return Num6(F->GetPropertyValue(Value));
		}
		if (const FIntProperty* I = CastField<FIntProperty>(P))
		{
			return FString::Printf(TEXT("%d"), I->GetPropertyValue(Value));
		}
		if (const FInt64Property* L = CastField<FInt64Property>(P))
		{
			return FString::Printf(TEXT("%lld"), L->GetPropertyValue(Value));
		}
		if (const FByteProperty* Y = CastField<FByteProperty>(P))
		{
			return FString::Printf(TEXT("%d"), Y->GetPropertyValue(Value));
		}
		if (const FBoolProperty* B = CastField<FBoolProperty>(P))
		{
			return B->GetPropertyValue(Value) ? TEXT("true") : TEXT("false");
		}
		if (const FStrProperty* S = CastField<FStrProperty>(P))
		{
			return S->GetPropertyValue(Value);
		}
		if (const FStructProperty* St = CastField<FStructProperty>(P))
		{
			if (St->Struct == TBaseStructure<FVector>::Get())
			{
				const FVector& V = *static_cast<const FVector*>(Value);
				return FString::Printf(TEXT("(X=%s,Y=%s,Z=%s)"), *Num6(V.X), *Num6(V.Y), *Num6(V.Z));
			}
			if (St->Struct == TBaseStructure<FRotator>::Get())
			{
				const FRotator& R = *static_cast<const FRotator*>(Value);
				return FString::Printf(TEXT("(P=%s,Y=%s,R=%s)"), *Num6(R.Pitch), *Num6(R.Yaw), *Num6(R.Roll));
			}
		}
		FString Text;
		P->ExportTextItem_Direct(Text, Value, nullptr, nullptr, PPF_None);
		return Text;
	}

	bool Call(const TArray<FString>& Tokens)
	{
		FString LibName, FnName;
		if (Tokens.Num() < 2 || !Tokens[1].Split(TEXT("."), &LibName, &FnName))
		{
			UE_LOG(LogUnrealRsBlueprint, Error, TEXT("usage: bpcall <Library>.<Function> <arg> ..."));
			return false;
		}
		UClass* Class = Library(LibName);
		if (!Class)
		{
			return false;
		}
		UFunction* Function = Class->FindFunctionByName(FName(*FnName));
		if (!Function)
		{
			UE_LOG(LogUnrealRsBlueprint, Error, TEXT("%s has no function %s"), *LibName, *FnName);
			return false;
		}
		const int32 Size = FMath::Max<int32>(Function->ParmsSize, 1);
		uint8* Params = static_cast<uint8*>(FMemory::Malloc(Size));
		FMemory::Memzero(Params, Size);
		Function->InitializeStruct(Params);
		int32 Next = 2;
		bool bOk = true;
		for (TFieldIterator<FProperty> It(Function); It && It->HasAnyPropertyFlags(CPF_Parm); ++It)
		{
			if (IsOutput(*It))
			{
				continue;
			}
			if (Next >= Tokens.Num())
			{
				UE_LOG(LogUnrealRsBlueprint, Error, TEXT("%s: missing %s %s"), *FnName, *TypeOf(*It), *It->GetName());
				bOk = false;
				break;
			}
			if (!SetArg(*It, It->ContainerPtrToValuePtr<void>(Params), Tokens[Next++]))
			{
				bOk = false;
				break;
			}
		}
		if (bOk && Next != Tokens.Num())
		{
			UE_LOG(LogUnrealRsBlueprint, Error, TEXT("%s: %d arguments too many"), *FnName, Tokens.Num() - Next);
			bOk = false;
		}
		if (bOk)
		{
			Class->GetDefaultObject()->ProcessEvent(Function, Params);
			TArray<FString> Outs;
			TArray<FString> Ins;
			for (int32 i = 2; i < Tokens.Num(); ++i)
			{
				Ins.Add(Tokens[i]);
			}
			for (TFieldIterator<FProperty> It(Function); It && It->HasAnyPropertyFlags(CPF_Parm); ++It)
			{
				if (IsOutput(*It))
				{
					Outs.Add(Result(*It, It->ContainerPtrToValuePtr<void>(Params)));
				}
			}
			FString Event = FString::Printf(TEXT("BPCall %s %s = %s"), *FnName, *FString::Join(Ins, TEXT(" ")),
				*FString::Join(Outs, TEXT(" ")));
			// Events are written into the JSON as they are.
			Event.ReplaceInline(TEXT("\\"), TEXT("\\\\"));
			Event.ReplaceInline(TEXT("\""), TEXT("\\\""));
			UnrealRsFramework::AddEvent(Event);
		}
		Function->DestroyStruct(Params);
		FMemory::Free(Params);
		return bOk;
	}

	bool List(const TArray<FString>& Tokens)
	{
		if (Tokens.Num() < 2)
		{
			return false;
		}
		UClass* Class = Library(Tokens[1]);
		if (!Class)
		{
			return false;
		}
		for (TFieldIterator<UFunction> F(Class, EFieldIteratorFlags::ExcludeSuper); F; ++F)
		{
			const FString Name = F->GetName();
			if (Tokens.Num() > 2 && !Name.Contains(Tokens[2]))
			{
				continue;
			}
			TArray<FString> Params;
			for (TFieldIterator<FProperty> P(*F); P && P->HasAnyPropertyFlags(CPF_Parm); ++P)
			{
				Params.Add(FString::Printf(TEXT("%s%s %s"), IsOutput(*P) ? TEXT("out ") : TEXT(""), *TypeOf(*P), *P->GetName()));
			}
			UE_LOG(LogUnrealRsBlueprint, Display, TEXT("bplist %s.%s(%s)"), *Tokens[1], *Name, *FString::Join(Params, TEXT(", ")));
		}
		return true;
	}
}

bool UnrealRsBlueprintCommand(const TArray<FString>& Tokens)
{
	return Tokens[0] == TEXT("bplist") ? List(Tokens) : Call(Tokens);
}
